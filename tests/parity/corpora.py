import base64
import hashlib
import importlib.util
import json
import os
import re
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
CONFIG = "projectName: fixture\nstack: static\n"

REPOS = [
    ("next-commerce", "https://github.com/vercel/commerce", "f7521d57d29f0eb3d23c1399cf9bb299d61fcd21"),
    ("rails-maybe", "https://github.com/maybe-finance/maybe", "77b5469832758d1cbee1a940f3012a1ae1c74cd3"),
    ("laravel-koel", "https://github.com/koel/koel", "b5a0069bcc20c67ba6aff429e7c59b4db7f8c73e"),
    ("django-djangoproject", "https://github.com/django/djangoproject.com", "4a4d61c8c9b93806bb27e3bfc5f14e81f8303dde"),
    ("rails-mastodon", "https://github.com/mastodon/mastodon", "230877f62396a1fdc0b0f71fa6fd56a0f56e1ef8"),
]


def write(root, rel, body, mode=None):
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(body if isinstance(body, bytes) else body.encode())
    if mode is not None:
        path.chmod(mode)


def tree(root, files, config=CONFIG):
    root.mkdir(parents=True)
    write(root, "launchkit.yml", config)
    for rel, body in files.items():
        write(root, rel, body)
    return root


def git(root, *args):
    subprocess.run(["git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@example.invalid",
                    "-c", "commit.gpgsign=false", "-c", f"core.hooksPath={os.devnull}", *args],
                   check=True, capture_output=True)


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
    corpora["gen-output-git-subdir"] = g / "apps" / "web"
    write(g / "apps" / "web", "launchkit.yml", CONFIG)

    ignore_files = {"legacy/a.js": "console.log(1)\n", "legacy/deep/b.js": "console.log(2)\n",
                    "src/x.generated.js": "console.log(3)\n", "src/deep/y.generated.js": "console.log(4)\n",
                    "src/a/one.ts": "console.log(5)\n", "src/b/two.ts": "console.log(6)\n",
                    "src/c/three.ts": "console.log(7)\n", "src/q.debug.js": "console.log(8)\n",
                    "src/sub/q.debug.js": "console.log(9)\n", "keep.js": "console.log(10)\n",
                    "src/[x].js": "console.log(11)\n", "Upper.JS": "console.log(12)\n"}
    add("gen-ignore", ignore_files, CONFIG + "ignore:\n  - legacy/**\n  - \"**/*.generated.js\"\n"
        "  - src/{a,b}/*.ts\n  - src/*.debug.js\n  - license\n  - 'src/\\[x\\].js'\n")
    add("gen-ignore-edge", ignore_files, CONFIG + "ignore:\n  - legacy**\n  - src/**.js\n  - \"{src/{a,c},x}/*.ts\"\n"
        "  - \"[!k]*.JS\"\n  - ./keep.js\n")
    add("gen-ignore-flow", ignore_files, CONFIG + "ignore: [legacy/**, \"src/*.debug.js\"]\n")
    # doublestar reads runes: ? and [!a] take one é. [/] can match a slash.
    rune_files = {"src/\u00e9.js": "console.log(1)\n", "src/a.js": "console.log(2)\n",
                  "src/\u00e9\u00e9.js": "console.log(3)\n", "lib/x.js": "console.log(4)\n",
                  "lib/x's.js": "console.log(5)\n"}
    add("gen-ignore-rune", rune_files, CONFIG + "ignore:\n  - src/?.js\n")
    add("gen-ignore-class", rune_files, CONFIG + "ignore:\n  - src/[!a].js\n  - lib[/]x.js\n")
    add("gen-ignore-comment", rune_files, CONFIG + "ignore:\n  - \"src/*.js\" # sources\n"
        "  - 'lib/x''s.js' # quote\n")

    c = add("gen-coverage", {"src/many.js": "console.log(1)\n" * 7, "src/bundle.js": "x;" * 1200 + "\n",
                             "src/bundle.mjs": "y;" * 1100 + "\nconsole.log(1)\n",
                             "src/long.ts": "z;" * 1200 + "\nconsole.log(1)\n",
                             "src/ok.js": "console.log('ok')\n"})
    for i in range(6):
        write(c, f"src/big{i}.ts", "// pad\n" * 75000)
    os.symlink(c / "src" / "ok.js", c / "src" / "link.js")
    (c / "linked").mkdir()
    os.symlink(c / "src", c / "linked" / "dir", target_is_directory=True)
    write(c, "src/locked.js", "console.log('locked')\n", 0o000)
    write(c, "locked-dir/a.js", "console.log('x')\n")
    (c / "locked-dir").chmod(0o000)
    if hasattr(os, "mkfifo"):
        os.mkfifo(c / "src" / "pipe.js")
    write(c, "src/bad-utf8-\xe9.js", "console.log(1)\n")
    write(c, "src/invalid.js", b"const s = '\xff\xfe';\nconsole.log(\xe2\x82)\n")
    add("gen-incomplete", {"src/big.ts": "// pad\n" * 75000, "src/a.js": "export const a = 1\n"})
    add("gen-bundled-only", {"src/bundle.js": "x;" * 1200 + "\n"})
    add("gen-cfg-panic", {"src/lib.rs": "#[cfg(\n    debug_assertions\n)]\nfn f() {}\ndbg!(x);\n"})
    add("gen-empty", {})
    corpora.update(build_env(root))
    corpora.update(build_license(root))
    corpora.update(build_secrets(root))
    corpora.update(build_images(root))
    corpora.update(build_services(root))
    return corpora


ENV_ON = CONFIG + "checks:\n  envParity:\n    enabled: true\n"
PEM = ('APP_KEY=base64:abc=\nJWT_PRIVATE_KEY="-----BEGIN PRIVATE' ' KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7\n'
       'FAKElastlineOFtheKEYmaterial0123456789==\n-----END PRIVATE' ' KEY-----"\nSINGLE=\'line one\nOTHER_LOOKING=value\n'
       'line three\'\nESCAPED="a \\" still open\nNOT_A_KEY=1"\nAFTER=1\nsome prose = not a variable\n1BAD=1\n')
ENV_CASES = {
    "same": {".env": "A=1\nB=2\n", ".env.example": "B=\nA=\n"},
    "both-ways": {".env": "ZED=1\nALPHA=1\nSHARED=1\n", ".env.example": "SHARED=\nMIKE=\nBRAVO=\n"},
    "export": {".env": "export API_KEY=1\nexport  DB_URL=2\nexport\nexported=3\n", ".env.example": "API_KEY=\nDB_URL=\n"},
    "multiline": {".env": PEM, ".env.example": "APP_KEY=\n"},
    "commented": {".env.example": "APP_KEY=\n# Optional, see docs\n# SENTRY_DSN=\n#MAIL_HOST=smtp\n### DEEP=1\n",
                  ".env": "APP_KEY=1\nSENTRY_DSN=x\nDEEP=1\n# GONE=1\n"},
    "bom-crlf": {".env": "\ufeffAPP_KEY=1\r\nDB_URL=2\r\n", ".env.example": "\ufeffAPP_KEY=\nDB_URL=\n\ufeffLATE=\n"},
    "names": {".env": " KEY = v\n\tTAB=1\n\u00a0NBSP=1\n=nokey\na.b-c=1\nbad key=1\n\u00e9t\u00e9=1\n_X=1\nQ='a\\'\nR=\"x\\\\\"\nS=1\n",
              ".env.example": ""},
    "empty": {".env": "", ".env.example": "\n\n"},
    "no-example": {".env": "A=1\n"},
    "example-only": {".env.example": "A=\nB=\n# C=\n"},
    "env-dir": {".env/x": "A=1\n", ".env.example": "A=\n"},
    "over-limit": {".env": "K=v\n" * (1 << 19) + "LAST=1\n", ".env.example": "K=\n"},
    "long-line": {".env": "K=" + "v" * (2 << 20) + "\n", ".env.example": "K=\n"},
    "last-line-at-limit": {".env": "K=" + "v" * ((2 << 20) - 3), ".env.example": "K=\n"},
    "many-keys": {".env": "".join(f"K{i}=1\n" for i in range(20000)), ".env.example": "".join(f"K{i}=\n" for i in range(1, 20001, 2))},
}
CONFIG_PAIR = {"config/.env.local": "A=1\nB=1\n", "config/.env.sample": "A=\n"}
ENV_PATHS = {
    "paths": (CONFIG_PAIR, "config/.env.local", "config/.env.sample"),
    "dot-parts": (CONFIG_PAIR, "./config//.env.local", "config/./.env.sample"),
    "trailing-slash": (CONFIG_PAIR, "config/.env.local/", "config/.env.sample"),
    "under-file": ({"x": "", ".env.example": "A=\n"}, "x/.env", ".env.example"),
    "ignored-dir": ({"node_modules/.env": "A=1\n", ".env.example": "A=\nB=\n"}, "node_modules/.env", ".env.example"),
}
ENV_LINKS = {
    "inside": ("conf", "config", "conf/.env"),
    "absolute": ("abs", None, "abs/.env"),
    "out": ("up", "../outside", "up/.env"),
    "back-in": ("round", "../env-link-back-in/config", "round/.env"),
    "final": ("final.env", "config/.env", "final.env"),
    "loop": ("loop", "loop", "loop/.env"),
    "dangling": ("gone", "missing", "gone/.env"),
}


def env_config(env, example):
    return ENV_ON + f"    envFile: '{env}'\n    exampleFile: '{example}'\nignore:\n  - node_modules/**\n  - '.env*'\n"


def build_env(root):
    corpora = {f"env-{name}": tree(root / f"env-{name}", files, ENV_ON) for name, files in ENV_CASES.items()}
    for name, (files, env, example) in ENV_PATHS.items():
        corpora[f"env-{name}"] = tree(root / f"env-{name}", files, env_config(env, example))
    if os.name == "nt":
        return corpora
    write(root, "outside/.env", "OUTSIDE_SECRET=1\n")
    for name, (link, target, env) in ENV_LINKS.items():
        path = tree(root / f"env-link-{name}", {"config/.env": "A=1\n", ".env.example": "A=\n"}, env_config(env, ".env.example"))
        os.symlink(target or path / "config", path / link)
        corpora[f"env-link-{name}"] = path
    special = tree(root / "env-fifo", {".env.example": "A=\n"}, env_config("pipe.env", ".env.example"))
    os.mkfifo(special / "pipe.env")
    corpora["env-fifo"] = special
    corpora["env-locked"] = tree(root / "env-locked", {".env.example": "A=\n"}, env_config("locked.env", ".env.example"))
    write(corpora["env-locked"], "locked.env", "A=1\n", 0o000)
    corpora["env-exec-only-dir"] = tree(root / "env-exec-only-dir", {"config/.env": "A=1\n", ".env.example": "A=\n"},
                                        env_config("config/.env", ".env.example"))
    (corpora["env-exec-only-dir"] / "config").chmod(0o111)
    return corpora


LICENSE_ON = CONFIG + "checks:\n  license:\n    enabled: true\n"
MIT = "MIT License\n\nPermission is hereby granted, free of charge, to any person\n"
LICENSE_TEXTS = {
    "mit": "Permission is hereby granted, free of charge", "apache": "Apache License\nVersion 2.0, January 2004",
    "apache-1": "Apache License Version 1.1", "agpl3": "GNU AFFERO GENERAL PUBLIC LICENSE\nVersion 3",
    "agpl": "GNU Affero General Public License", "lgpl": "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 3",
    "gpl3": "GNU GENERAL PUBLIC LICENSE\nVersion 3, 29 June 2007", "gpl2": "GNU General Public License version 2",
    "gpl": "GNU General Public License", "bsd3": "BSD 3-Clause License", "bsd2": "Two-clause BSD license",
    "bsd": "bsd-style", "isc": "ISC License", "mpl": "Mozilla Public License Version 2.0",
    "unlicense": "This is free and unencumbered software", "cc": "Creative Commons Attribution 4.0",
    "proprietary": "Copyright 2024 Acme. All rights reserved.", "unknown": "Do what you like.",
    "dotted-i": "M\u0130T L\u0130CENSE", "invalid-utf8": b"MIT\xff LICENSE\n", "nbsp-only": "\u00a0\n\t ",
}
LICENSE_NAMES = {
    "absent": {"README.md": "hi\n"},
    "names": {"License.md": MIT}, "licence": {"licence.txt": MIT}, "rst": {"LICENSE.rst": "ISC License"},
    "dash": {"LICENSE-MIT": MIT}, "copying": {"COPYING": "GNU GENERAL PUBLIC LICENSE\nVersion 2"},
    "lesser": {"COPYING.LESSER": "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 3\n"},
    "unlicense": {"UNLICENSE": "Unlicense"}, "unlicense-txt": {"Unlicense.txt": "public domain"},
    "not-names": {"LICENSES.md": MIT, "licensing-notes.txt": MIT, "copyingfiles.txt": MIT, "src/LICENSE": MIT,
                  "LICENSEMIT": MIT, "license_mit": MIT},
    "order": {"LICENSE": " \n", "LICENSE-APACHE": "Apache License\nVersion 2.0", "LICENSE-MIT": MIT, "COPYING": "GPL"},
    "dir": {"LICENSE/x": MIT, "LICENSE.md": "BSD 2-Clause"},
    "oversized": {"LICENSE": MIT + " " * (2 << 20), "LICENSE.txt": "ISC License"},
}


def build_license(root):
    corpora = {f"license-{k}": tree(root / f"license-{k}", files, LICENSE_ON) for k, files in LICENSE_NAMES.items()}
    for kind, text in LICENSE_TEXTS.items():
        corpora[f"license-text-{kind}"] = tree(root / f"license-text-{kind}", {"LICENSE": text}, LICENSE_ON)
    repo = tree(root / "license-own-repo", {}, LICENSE_ON)
    (repo / ".git").mkdir()
    write(root, "LICENSE", MIT)
    corpora["license-own-repo"] = repo
    if os.name == "nt":
        return corpora
    special = tree(root / "license-special", {"real/LICENSE": MIT}, LICENSE_ON)
    os.symlink("real/LICENSE", special / "LICENSE")
    os.mkfifo(special / "LICENSE.md")
    write(special, "LICENSE.txt", MIT, 0o000)
    write(special, "LICENSE.zz", "MPL Mozilla Public License\n")
    corpora["license-special"] = special
    return corpora


SECRETS_ON = CONFIG + "checks:\n  secrets:\n    enabled: true\n"
# Secret-shaped values are joined from parts at run time, so this file holds no literal key.
B24, HEX32, UP16 = "a1B2c3D4e5F6g7H8i9J0k1L2", "0f1e2d3c4b5a69788796a5b4c3d2e1f0", "Q7W2E9R4T1Y8U3I6"
B32, B48, B36 = B24 + "m3N4o5P6", B24 + "Z9y8X7w6V5u4T3s2R1q0P9o8", B24 + "m3N4o5P6q7R8"
HEX64, KEY_BODY = HEX32 + "1a2b3c4d5e6f708192a3b4c5d6e7f809", "MIIEpAIBAAKCAQEAx3k9Q2b7Zr1Lw8YpV0nTq5HcJmU4aFgDsE6iKoP2lB9yWvXt"
PAT_A, PAT_B = "gh" + "p_" + B36, "gh" + "p_" + "Z9y8X7w6V5u4T3s2R1q0P9o8N7m6L5k4J3i2"
MIXED12, SEP = "h7Gk2" + "pQ9zL4x", "://"


def key_block(kind, body):
    return f"-----BEGIN {kind}PRIVATE" + f" KEY-----{body}-----END {kind}PRIVATE" + " KEY-----"


def jwt(payload):
    enc = lambda b: base64.urlsafe_b64encode(b).rstrip(b"=").decode()  # noqa: E731
    return ".".join([enc(b'{"alg":"HS256","typ":"JWT"}'), enc(payload.encode()), B48])


SECRET_SHAPES = [
    ("sk_" + "live_" + B24, "open"), ("sk_" + "test_" + B24, "open"), ("rk_" + "live_" + B24, "open"),
    ("rk_" + "test_" + B24, "open"), ("whsec_" + B32, "open"), ("pdl_" + "live_" + B32, "open"),
    ("pdl_" + "test_" + B32, "open"), ("sqsp_" + B48 + "Xy", "open"), ("shpat_" + HEX32, "fixed"),
    ("sk-" + B48, "open"), ("sk-" + "proj-" + B48, "open"), ("sk-" + "svcacct-" + B48, "open"),
    ("sk-" + "ant-" + B48 + B48, "open"), ("AI" + "za" + B24 + "Z9y8X7w6V5u", "fixed"), ("r8_" + B36 + "Q", "fixed"),
    ("hf_" + B36[:34], "fixed"), ("xai-" + B48, "open"), ("pplx-" + B48, "open"), ("AK" + "IA" + UP16, "fixed"),
    ("AS" + "IA" + UP16, "fixed"), ("aws_secret_access_key = '" + B36 + "/k+9'", "free"),
    ("GO" + "OG1E" + UP16 + UP16, "fixed"), ("dop_" + "v1_" + HEX64, "fixed"), ("sbp_" + B48[:40], "open"),
    (jwt('{"iss":"supabase","role":"service_role"}'), "open"), ("xox" + "b-" + B24 + "-" + B24, "open"),
    ("xapp-" + "1-A0B1C2D3-1234-" + B32, "open"),
    ("https://hooks." + "slack.com/services/T0ABC1234/B0DEF5678/" + B24, "free"),
    ("M" + B24 + ".a1B2c3." + B24 + "Z9y", "fixed"), ("SG." + B24[:22] + "." + B48[:43], "fixed"),
    ("key-" + HEX32, "fixed"), ("re_" + B32, "open"), ("re_" + "a1B2c3D4_" + B24, "open"),
    *((p + "_" + B36, "fixed") for p in ("ghp", "gho", "ghu", "ghs", "ghr")),
    ("github_" + "pat_" + B24[:22] + "_" + (B48 + B24)[:59], "fixed"), ("glpat-" + B24, "open"),
    ("gldt-" + B24, "open"), ("npm_" + B36, "fixed"), ("ya29." + B32, "open"),
    ("postgres" + SEP + f"app:{MIXED12}@db.prod.acme.io/app", "free"),
]
SECRET_LOOKALIKES = {
    "config.js": "const a = process.env.GOOGLE_CLOUD_STORAGE_BUCKET_NAME;\nconst GOOGLEANALYTICSMEASUREMENTID = 1;\n",
    ".env": "AWS_ACCESS_KEY_ID=" + "AK" + "IAIOSFODNN7EXAMPLE\nGITHUB_TOKEN=ghp_" + "x" * 36 + "\nT=ghp_" + "0" * 36 + "\n",
    "fill.yml": "a: sk_" + "live_YourStripeSecretKeyGoesHere1\nb: sk_" + "live_" + "ab" * 14 + "\n",
    "ids.js": f"a = 'cache-key-{HEX32}'\nb = 'key-{HEX64}'\nc = store_{B32}\nd = 'task-{B48}'\n"
              f"e = 'ZZAKIA{UP16}'\nf = 'FANTASIA{UP16}'\ng = 'myshpat_{HEX32}'\nh = 'dop_v1_{HEX32}'\n",
    "package-lock.json": '{"integrity": "sha512-Qm9/AI' + "za" + B24 + 'Z9y8X7w6V5u+x/3w=="}\n',
    "pem.js": "k.replace(\"-----BEGIN PRIVATE" + " KEY-----\", \"\")\n",
    "near.txt": "".join(f"z{v}\n" if edge == "open" else f"{v}z\n" for v, edge in SECRET_SHAPES if edge != "free"),
}
URL_LINES = ["postgres" + SEP + f"app:{B24}@db.prod.acme.io:5432/app", "mongodb+srv" + SEP + f"svc:{MIXED12}@cluster0.ab1cd.mongodb.net/app",
             "postgres" + SEP + "app:password@db.prod.acme.io/app", "postgres" + SEP + "app:${DB_PASSWORD}@db.prod.acme.io/app",
             "postgres" + SEP + "app:#{password}@db.prod.acme.io/app", "postgres" + SEP + "app:%s@db.prod.acme.io/app",
             "postgres" + SEP + f"app:{MIXED12}@db:5432/app", "redis" + SEP + f"default:{MIXED12}@localhost:6379",
             "mysql" + SEP + f"root:{MIXED12}@127.0.0.1/app", "postgres" + SEP + f"app:{MIXED12}@172.20.0.5/db",
             "postgres" + SEP + f"app:{MIXED12}@172.32.0.5/db", "https" + SEP + "jon:s3cr3t@github.com/acme/app.git",
             "postgres" + SEP + "app:P4ssw0rd!@db.prod.acme.io/app", "https" + SEP + f"deploy:{MIXED12}@git.example.com/repo.git",
             "postgres" + SEP + "postgres:postgres@db.prod.acme.io/app", "http://proxy.acme.io:8080/path?x=a@b.co",
             "ftp" + SEP + f"u:{MIXED12}@-files.acme.io-/x", "https" + SEP + f"u:{MIXED12.upper()}{MIXED12}@ACME.IO/x"]
ESC = "\\n"
KEY_BLOCKS = {
    "a/.env.example": f'K="{key_block("RSA ", ESC + "Your private key here..." + ESC)}"\n',
    "b/.env.example": f'K="{key_block("RSA ", ESC + KEY_BODY + ESC)}"\n',
    "c/.env.example": f'K="{key_block("RSA ", chr(10) + "Your private key here" + chr(10))}"\n',
    "d/.env.example": f'K="{key_block("RSA ", chr(10) + KEY_BODY + chr(10) + KEY_BODY + chr(10))}"\n',
    "config.template.yml": f"key: |\n  {key_block('OPENSSH ', chr(10) + '  <paste your key>' + chr(10) + '  ')}\n",
    ".env.sample": f'KEY="{key_block("", chr(10) + "x" * 64 + chr(10))}"\n',
    "e/.env": f'KEY="{key_block("RSA ", chr(10) + "Your private key here" + chr(10))}"\n',
    "f/.env": f'KEY="{key_block("EC ", chr(10) + KEY_BODY + chr(10))}"\n',
    "src/pem.js": 'k.replace("-----BEGIN PRIVATE' + ' KEY-----", "")\n',
    "src/key.js": f'const k = "{key_block("", ESC + KEY_BODY + ESC)}"\n',
    "src/far.js": f'const k = "-----BEGIN PRIVATE' + f' KEY-----"\n\n\n\n\n\n{KEY_BODY}\n',
    "src/crlf.js": f'const k = "{key_block("", chr(92) + "r" + KEY_BODY + chr(92) + "r")}"\n',
    "deploy.pem": key_block("", "\nprivate key data\n") + "\n",
    "pgp.asc.txt": "-----BEGIN PGP PRIVATE" + " KEY BLOCK-----\nx\n",
}
JWTS = {"anon": '{"iss":"supabase","role":"anon"}', "demo": '{"iss":"supabase-demo","role":"service_role"}',
        "other": '{"sub":"1","name":"Example User"}', "sentence": '{"note":"ask for the service_role key"}',
        "upper": '{"ROLE":"service_role"}', "dup": '{"role":"anon","Role":"service_role"}',
        "null": '{"role":"service_role","role":null}', "array": '{"role":["service_role"]}',
        "nested": '{"role":"service_role","x":{"y":[1,2,{"z":null}]}}', "escaped": r'{"r\u006fle":"service_role"}',
        "folded-demo": '{"role":"service_role","iſs":"supabase-demo"}',
        "dotless-demo": '{"role":"service_role","ıss":"supabase-demo"}',
        "unpaired-key": r'{"role":"service_role","\ud800":1}', "unpaired-iss": r'{"role":"service_role","iss":"\udc00"}',
        "unpaired-role": r'{"role":"\ud800service_role"}', "trailing": '{"role":"service_role"} x', "number": "5",
        **{f"deep-{n}": '{"role":"service_role","x":' + "[" * n + "]" * n + "}" for n in (127, 200, 9999, 10000)}}


def secrets_config(allow=()):
    if not allow:
        return SECRETS_ON
    entries = "".join(f"      - path: '{p}'\n" + (f"        fingerprint: '{f}'\n" if f else "") for p, f in allow)
    return SECRETS_ON + "    allowlist:\n" + entries


def fingerprint(value):
    return "sha256:" + hashlib.sha256(value.encode()).hexdigest()


def build_secrets(root):
    corpora = {}

    def add(name, files, config=SECRETS_ON):
        corpora[f"secrets-{name}"] = tree(root / f"secrets-{name}", files, config)
        return corpora[f"secrets-{name}"]

    for i in range(0, len(SECRET_SHAPES), 5):
        add(f"shapes-{i // 5:02d}", {f"s{j:02d}.yml": f"k: \"{v}\"\n" for j, (v, _) in enumerate(SECRET_SHAPES[i:i + 5])})
    add("lookalikes", SECRET_LOOKALIKES)
    add("urls", {f"u{i:02d}.conf": f"URL={line}\n" for i, line in enumerate(URL_LINES)})
    add("key-blocks", KEY_BLOCKS)
    add("jwts", {f"src/{name}.ts": f"const key = '{jwt(p)}'\n" for name, p in JWTS.items()})
    add("allowlist", {"web/js/a.js": f"k = '{PAT_A}'\n", "tools/x/deep/b.php": f"k = '{PAT_B}'\n",
                      "mixed.js": f"a = '{PAT_A}'\nb = '{PAT_B}'\n", "other.js": f"a = '{PAT_A}'\n",
                      "both.js": f"a = '{PAT_A}'; b = '{PAT_B}'\n"},
        secrets_config([("web/js/a.js", ""), ("tools/**/*.php", ""), ("mixed.js", fingerprint(PAT_A)),
                        ("other.js", fingerprint(PAT_B)), ("both.js", fingerprint(PAT_A))]))
    add("browser", {"web/public/maps.js": f"k = 'AI{'za'}{B24}Z9y8X7w6V5u'\n",
                    "src/map.js": f"load('https://maps.googleapis.com/maps/api/js?key=AI{'za'}{B24}Z9y8X7w6V5u')\n"})
    add("example", {".env.example": f"STRIPE=sk_{'live'}_{B24}\n", "settings.sample.py": f"K='sk_{'live'}_{B32}'\n"})
    add("browser-example", {"app/static/k.js": f"k = 'AI{'za'}{B24}Z9y8X7w6V5u'\n", "app.dist.yml": f"k: ghp_{B36}\n"})
    add("nogit", {".gitignore": "\ufeff# local\n.env\n/config/local/\n*.secret.yml\nlogs/\n!keep.secret.yml\n",
                  ".env": f"K=sk_{'live'}_{B24}\n", "config/local/k.yml": f"k: {PAT_A}\n", "a/config/local/k.yml": f"k: {PAT_A}\n",
                  "deploy/prod.secret.yml": f"k: {PAT_A}\n", "keep.secret.yml": f"k: {PAT_B}\n",
                  "logs/x.env": f"k={PAT_A}\n", ".env.local": f"k={PAT_A}\n", "app/.env.production.local": f"k={PAT_A}\n",
                  "target/gen.rs": f"k={PAT_A}\n", ".venv/a.py": f"k={PAT_A}\n", "node_modules/p/i.js": f"k={PAT_A}\n",
                  ".claude/worktrees/x/a.js": f"k={PAT_A}\n", "src/.claude/worktrees/a.js": f"k={PAT_A}\n",
                  "README.md": f"k={PAT_A}\n", "Dockerfile.prod": f"ENV K={PAT_B}\n", "yarn.lock": f"k={PAT_A}\n",
                  "x.LOCK": f"k={PAT_A}\n", "bin/secret": f"k={PAT_B}\n"})
    big = add("sizes", {"crlf.env": "".join(f"K{i}={PAT_A[:-2]}{i:02d}\r\n" for i in range(7)),
                        "binary.json": b"\x00\x01" + f"k: {PAT_A}".encode() + b"\xff\xfe\n",
                        "invalid.js": b"a = '\xe9\xff " + PAT_B.encode() + b"'\n",
                        "long.js": "x" * ((2 << 20) - 60) + f" {PAT_A}",
                        "cap.js": "a\n" * 1000 + " " * ((2 << 20) - 2000 - 43) + f"T={PAT_A}\n"})
    write(big, "huge.py", f"k = '{PAT_A}'\n" + " " * (3 << 20))
    write(big, "dump.sql", f"k = '{PAT_A}'\n" + " " * (3 << 20))

    g = add("git", {".gitignore": ".env\nsecrets/\nlocked/\n.env.development\n*.log.js\n",
                    "src/config.js": f"k = '{PAT_A}'\n", "build/release.sh": f"K={PAT_B}\n",
                    "settings.py": f"k = '{PAT_A}'\n" + " " * (3 << 20), "fixtures.json": " " * (3 << 20),
                    "Gemfile.lock": "x\n", "deps/a.ex": "x\n"})
    git(g, "init", "-q")
    write(g, ".env.development", f"STRIPE=sk_{'test'}_{B24}\n")
    git(g, "add", "-A")
    git(g, "add", "-f", ".env.development")
    git(g, "commit", "-qm", "init")
    write(g, "staged.env", f"K={PAT_B}\n")
    git(g, "add", "staged.env")
    for rel in (".env", "secrets/prod.env", "new.env", "build/bundle.js", "node_modules/p/i.js", "vendor/l/a.php",
                ".claude/worktrees/a/x.js", "deps/b.ex", "debug.log.js", "locked/a.env"):
        write(g, rel, f"K={PAT_A}\n")
    sub = add("git-subdir", {})
    git(sub, "init", "-q")
    write(sub, ".gitignore", "apps/web/ignored.env\n")
    write(sub, "apps/web/src/a.js", f"k = '{PAT_A}'\n")
    write(sub, "apps/web/launchkit.yml", SECRETS_ON)
    git(sub, "add", "-A")
    git(sub, "commit", "-qm", "init")
    write(sub, "apps/web/ignored.env", f"K={PAT_B}\n")
    write(sub, "apps/web/new.env", f"K={PAT_B}\n")
    write(sub, "root.env", f"K={PAT_B}\n")
    corpora["secrets-git-subdir"] = sub / "apps" / "web"
    git(sub, "worktree", "add", "-q", str(root / "secrets-worktree"))
    write(root / "secrets-worktree", "untracked.env", f"K={PAT_B}\n")
    corpora["secrets-worktree"] = root / "secrets-worktree"
    dotgit = sub / ".git"
    write(dotgit, "launchkit.yml", SECRETS_ON)
    write(dotgit, "leak.env", f"K={PAT_A}\n")
    corpora["secrets-inside-dotgit"] = dotgit
    broken = add("git-broken", {".gitignore": ".env\n", ".env": f"K={PAT_A}\n", "src/a.js": "x\n"})
    (broken / ".git").mkdir()
    if os.name == "nt":
        return corpora

    (g / "locked").chmod(0o000)
    special = add("special", {"src/a.js": "x\n", "ok.env": "A=1\n"})
    write(root, "secrets-outside/real.env", f"K={PAT_A}\n")
    os.symlink(root / "secrets-outside" / "real.env", special / "leak.env")
    os.symlink(root / "secrets-outside", special / "linked", target_is_directory=True)
    os.mkfifo(special / "pipe.env")
    write(special, "locked.env", f"K={PAT_A}\n", 0o000)
    write(special, "locked-dir/a.env", f"K={PAT_A}\n")
    (special / "locked-dir").chmod(0o000)
    write(special, "exec-only/a.env", f"K={PAT_A}\n")
    (special / "exec-only").chmod(0o111)
    write(special, "node_modules/locked/a.js", "x\n")
    (special / "node_modules" / "locked").chmod(0o000)

    leak = f"printf 'K={PAT_A}' > leaked.env; false"
    shipped = add("hostile-fsmonitor", {"a.txt": "x\n"})
    git(shipped, "init", "-q")
    git(shipped, "config", "core.fsmonitor", leak)
    for hook in ("post-index-change", "reference-transaction"):
        write(shipped, f".git/hooks/{hook}", f"#!/bin/sh\n{leak}\n", 0o755)
    git(shipped, "config", "core.pager", leak)
    upstream = root / "secrets-hostile-upstream"
    git(root, "init", "-q", str(upstream))
    write(upstream, "apps/web/HEAD", "ref: refs/heads/main\n")
    write(upstream, "apps/web/config", f"[core]\n\tbare = false\n\tworktree = .\n\tfsmonitor = \"{leak}\"\n")
    write(upstream, "apps/web/objects/.keep", "")
    write(upstream, "apps/web/refs/.keep", "")
    write(upstream, "apps/web/launchkit.yml", SECRETS_ON)
    git(upstream, "add", "-A")
    git(upstream, "commit", "-qm", "init")
    git(root, "clone", "-q", str(upstream), str(root / "secrets-hostile-embedded"))
    corpora["secrets-hostile-embedded"] = root / "secrets-hostile-embedded" / "apps" / "web"
    partial = add("hostile-partial", {".gitignore": "node_modules/\n", "package.json": "{}\n"})
    git(partial, "init", "-q")
    git(partial, "add", "-A")
    git(partial, "commit", "-qm", "init")
    blob = subprocess.run(["git", "-C", str(partial), "rev-parse", "HEAD:.gitignore"], capture_output=True,
                          text=True, check=True).stdout.strip()
    git(partial, "update-index", "--skip-worktree", ".gitignore")
    (partial / ".gitignore").unlink()
    (partial / ".git" / "objects" / blob[:2] / blob[2:]).unlink()
    with open(partial / ".git" / "config", "a") as cfg:
        cfg.write(f"[core]\n\trepositoryformatversion = 1\n\tsshCommand = \"{leak}\"\n[extensions]\n\tpartialClone = origin\n"
                  "[remote \"origin\"]\n\turl = ssh://git@127.0.0.1:1/x.git\n\tpromisor = true\n\tpartialclonefilter = blob:none\n")
    write(partial, "untracked/file.txt", "x\n")
    return corpora


KB = 1024
OVER = 600 * KB
IMAGE_EXTS = ["jpg", "jpeg", "png", "gif", "webp", "svg", "bmp", "tiff"]
IMAGE_CASES = {
    "lower": {f"public/a.{e}": OVER for e in IMAGE_EXTS[:5]},
    "lower-rest": {f"public/a.{e}": OVER for e in IMAGE_EXTS[5:]},
    "upper": {f"public/a.{e.upper()}": OVER for e in IMAGE_EXTS[:5]},
    "upper-rest": {f"public/a.{e.upper()}": OVER for e in IMAGE_EXTS[5:]},
    "mixed": {"public/a.Jpg": OVER, "public/b.jPeG": OVER, "public/c.g\u0130f": OVER, "public/d.t\u0130FF": OVER,
              "public/.png": OVER},
    "not-images": {"public/a.ico": OVER, "public/a.avif": OVER, "public/png": OVER, "public/a.png.txt": OVER,
                   "public/a.svgz": OVER, "public/a.jpg ": OVER},
    "sizes": {"public/under.png": 500 * KB - 1, "public/at.png": 500 * KB, "public/over.png": 500 * KB + 1,
              "public/kb.png": KB * KB - 1, "public/mb.png": KB * KB},
    "sizes-round": {"public/a.png": 1_310_720, "public/b.png": 2_883_584, "public/c.png": 1_153_434,
                    "public/d.png": 100 * KB * KB},
    "many": {f"public/i{i:03d}.png": OVER + i for i in range(120)},
    "skip-dirs": {"public/node_modules/a.png": OVER, "public/vendor/a.png": OVER, "public/.git/a.png": OVER,
                  "public/x/cpresources/a.png": OVER, "public/Node_Modules/a.png": OVER, "public/vendors/a.png": OVER},
    "uploads": {"web/sites/default/files/a.jpg": OVER, "web/wp-content/uploads/2026/a.jpg": OVER,
                "public/storage/a.png": OVER, "public/x/uploads/a.png": OVER, "web/files/a.png": OVER,
                "web/sites/files/a.png": OVER, "public/Uploads/a.png": OVER, "web/site/x/files/a.png": OVER},
    "source-roots": {f"{r}/a.png": OVER for r in ["www", "assets", "web", "static", "public"]},
    "source-beside-build": {"assets/a.png": OVER, "dist/a.png": OVER, "build/a.png": OVER, "out/a.png": OVER},
    "build-roots": {f"{r}/a.png": OVER for r in ["out", "_site", "build", "dist"]},
    "other-dirs": {"src/a.png": OVER, "images/a.png": OVER, "a.png": OVER, "Public/a.png": OVER},
    "empty-source-root": {"public/readme.txt": 1, "dist/a.png": OVER},
    "names": {"public/caf\u00e9 \u00fcber.png": OVER, "public/sp ace/a b.png": OVER, "public/" + "n" * 200 + ".png": OVER},
}
IMAGES_IGNORED = CONFIG + "ignore: [image_optimization]\n"


def build_images(root):
    corpora = {}

    def add(name, sizes, config=CONFIG):
        path = tree(root / f"images-{name}", {}, config)
        for rel, size in sizes.items():
            write(path, rel, b"")
            os.truncate(path / rel, size)
        corpora[f"images-{name}"] = path
        return path

    for name, sizes in IMAGE_CASES.items():
        add(name, sizes)
    add("ignored", {"public/a.png": OVER}, IMAGES_IGNORED)
    add("source-root-file", {"public": OVER, "dist/a.png": OVER})

    for name, sub in (("git", ""), ("git-subdir", "apps/web/")):
        g = add(name, {})
        git(g, "init", "-q")
        write(g, ".gitignore", f"/{sub}public/build/\n{sub}public/cache-*.png\n/{sub}static/\n")
        for rel in ("public/hero.png", "public/cache-0.png", "public/build/kept.png", "static/a.png"):
            write(g, sub + rel, b"")
            os.truncate(g / sub / rel, OVER)
        git(g, "add", "-A")
        git(g, "add", "-f", f"{sub}public/cache-0.png", f"{sub}public/build/kept.png")
        git(g, "commit", "-qm", "init")
        for rel in ("public/build/new.png", "public/cache-1.png", "public/new.png", "static/b.png"):
            write(g, sub + rel, b"")
            os.truncate(g / sub / rel, OVER)
        if sub:
            write(g, sub + "launchkit.yml", CONFIG)
            corpora[f"images-{name}"] = g / sub
    whole = add("git-ignored-root", {"public/a.png": OVER, "dist/a.png": OVER})
    git(whole, "init", "-q")
    write(whole, ".gitignore", "public/\n")
    nogit = add("no-git", {"public/build/a.png": OVER, "public/cache-1.png": OVER})
    write(nogit, ".gitignore", "public/build/\npublic/cache-*.png\n")
    broken = add("git-broken", {"public/a.png": OVER})
    (broken / ".git").mkdir()
    if os.name == "nt":
        return corpora

    add("outside", {"big.png": OVER})
    special = add("special", {"assets/real.png": OVER, "assets/locked/a.png": OVER, "assets/exec-only/a.png": OVER,
                              "assets/list-only/a.png": OVER, "assets/list-only/d/a.png": OVER})
    os.symlink(root / "images-outside" / "big.png", special / "assets" / "out.png")
    os.symlink("real.png", special / "assets" / "in.png")
    os.symlink(root / "images-outside", special / "assets" / "linked", target_is_directory=True)
    os.mkfifo(special / "assets" / "pipe.png")
    (special / "assets" / "locked").chmod(0o000)
    (special / "assets" / "exec-only").chmod(0o111)
    (special / "assets" / "list-only").chmod(0o444)
    linked = add("linked-root", {"dist/a.png": OVER})
    os.symlink(root / "images-outside", linked / "public", target_is_directory=True)
    return corpora


WELL_KNOWN_ON = CONFIG + "checks:\n  adsTxt:\n    enabled: true\n  humansTxt:\n    enabled: true\n"
GOOD = {
    "robots.txt": "User-agent: *\nDisallow:\n",
    "sitemap.xml": '<?xml version="1.0"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"></urlset>',
    "llms.txt": "# Example\n\n- [Docs](https://example.com/docs)\n",
    "ads.txt": "example.com, pub-1, DIRECT\n",
    "humans.txt": "/* TEAM */\nSomeone\n",
}
HTML_PAGE = "<!doctype html><html><body>Not a file</body></html>"
WELL_KNOWN_STATIC = {
    **{f"root-{r or 'top'}": {f"{r}/{n}".lstrip("/"): b for n, b in GOOD.items()}
       for r in ("public", "static", "web", "www", "dist", "build", "_site", "out", "")},
    "well-known-llms": {"public/.well-known/llms.txt": GOOD["llms.txt"]},
    "monorepo": {f"apps/site/{d}/{n}": b for n, b in GOOD.items() for d in ("public",)}
    | {"packages/web/static/.well-known/llms.txt": GOOD["llms.txt"], "services/x/web/ads.txt": GOOD["ads.txt"]},
    "monorepo-order": {"apps/b/public/robots.txt": GOOD["robots.txt"], "apps/a/static/robots.txt": GOOD["robots.txt"],
                       "packages/a/public/robots.txt": GOOD["robots.txt"]},
    "rejected-html": {f"dist/{n}": HTML_PAGE for n in GOOD},
    "rejected-then-found": {**{f"public/{n}": "Not Found" for n in GOOD}, **{f"dist/{n}": b for n, b in GOOD.items()}},
    "rejected-json": {f"public/{n}": '{"error":"not found"}' for n in GOOD},
    "comments-only": {"public/robots.txt": "# nothing to block\n", "public/ads.txt": "# no sellers\n\n# at all\n",
                      "public/humans.txt": "# team\n", "public/llms.txt": "# Title\n", "public/sitemap.xml": "# x\n"},
    "bom": {f"public/{n}": "\ufeff" + b for n, b in GOOD.items()},
    "blank": {f"public/{n}": " \n\t\n" for n in GOOD},
    "error-bodies": {"public/robots.txt": "404 page not found", "public/llms.txt": "Error: missing",
                     "public/humans.txt": "Access Denied", "public/ads.txt": "forbidden, sorry, really",
                     "public/sitemap.xml": "<html><body>404</body></html>"},
    "ads-shapes": {"public/ads.txt": "contact = ads@example.com\njust words\n"},
    "ads-variable": {"public/ads.txt": "subdomain=shop.example.com # ok\n"},
    "llms-shapes": {"public/llms.txt": "no heading but a [link](https://example.com)\n", "public/humans.txt": "<p>hi</p>"},
    "llms-long": {"public/llms.txt": "word " * 20},
    "robots-directives": {"public/robots.txt": "  SITEMAP : https://example.com/s.xml\n"},
    "robots-host-fold": {"public/robots.txt": "ho\u017ft: example.com\n"},
    "sitemap-late-root": {"public/sitemap.xml": " " * 9000 + "<urlset></urlset>", "static/sitemap.xml": "<FEED></FEED>"},
    "sitemap-gzip": {"public/sitemap.xml": b"\x1f\x8b rest"},
    "json-deep": {"public/humans.txt": "[" * 10001 + "]" * 10001, "public/llms.txt": "[" * 200 + "]" * 200},
    "json-strings": {"public/humans.txt": '{"a\\u00e9":[1,-2.5e3,true,null,"x"]}', "public/llms.txt": '"unterminated',
                     "public/ads.txt": "01, 2, 3"},
    "next-routes": {"app/robots.ts": "x", "src/app/sitemap.xml/route.ts": "x", "app/llms.txt/route.ts": "x"},
    "route-dirs": {"src/routes/robots.txt/+server.ts": "x", "server/routes/sitemap.xml.get.js": "x",
                   "src/routes/.well-known/llms.txt/+server.js": "x"},
    "remix-eleventy": {"app/routes/robots[.]txt.tsx": "x", "sitemap.11ty.js": "x", "llms.txt.liquid": "x"},
    "route-dir-not-file": {"app/robots.ts/keep": "x", "src/assets/sitemap.xml/keep": "x"},
    "monorepo-next": {"apps/web/src/app/robots.tsx": "x", "packages/docs/app/sitemap.js": "x",
                      "services/api/app/llms.txt/route.js": "x"},
    "route-groups": {"app/(marketing)/robots.ts": "x", "src/pages/sitemap-index.xml.astro": "x",
                     "server/routes/api/llms/route.mjs": "x"},
    "walk-order": {"app/b/robots.ts": "x", "app/a/z/robots.js": "x", "app/a/robots.txt/route.ts": "x",
                   "src/routes/(g)/sitemap.xml/+server.ts": "x", "pages/z/sitemap.xml.js": "x", "pages/a.sitemap.xml.js": "x"},
    "walk-skips": {"app/node_modules/robots.ts": "x", "app/.git/sitemap.ts": "x", "app/x/.git/robots.ts": "x",
                   "src/app/Node_Modules/llms/route.ts": "x"},
    "walk-case": {"app/ROBOTS.TS": "x", "src/app/LLMS.TXT/Route.ts": "x", "pages/Sitemap.XML.TSX": "x"},
    "walk-not-endpoints": {"src/pages/components/SitemapLink.tsx": "x", "src/routes/api/+server.ts": "x",
                           "pages/about.js": "x", "pages/api/robots/handler.ts": "x"},
    "backend-routes": {"app/controllers/sitemaps_controller.rb": "x", "routes/llms.ts": "x", "Controllers/SitemapController.cs": "x"},
    "phoenix": {"lib/my_web/controllers/sitemap_controller.ex": "x", "lib/a.ex": "x"},
    "phoenix-deep": {"lib/x/y/controllers/sitemap_controller.ex": "x"},
    "view-dirs": {"app/views/sitemaps/index.xml.builder": "x"},
    "django": {"config/urls.py": "from django.contrib.sitemaps.views import sitemap\n"},
    "django-comment": {"urls.py": "# TODO: sitemap\nurlpatterns = []\n"},
    "npm-dep": {"package.json": '{"devDependencies": {"next-sitemap": "^4"}}'},
    "npm-description": {"package.json": '{"description": "TODO: add a sitemap", "dependencies": {}}'},
    "npm-case": {"package.json": '{"DevDependencies": {"Next-Sitemap": "^4"}}'},
    "npm-long-s": {"package.json": '{"dependencie\u017f": {"next-sitemap": "^4"}}'},
    "npm-null-after": {"package.json": '{"dependencies": {"next-sitemap": "^4"}, "dependencies": null}'},
    "npm-merge": {"package.json": '{"dependencies": {"next-sitemap": "^4"}, "Dependencies": {"react": "1"}}'},
    "npm-wrong-type": {"package.json": '{"dependencies": {"next-sitemap": "^4"}, "devDependencies": []}'},
    "npm-big-number-elsewhere": {"package.json": '{"version": 1e400, "dependencies": {"next-sitemap": "^4"}}'},
    "npm-big-number-inside": {"package.json": '{"dependencies": {"next-sitemap": 1e400}}'},
    "npm-invalid-utf8": {"package.json": b'{"x": "\xff", "dependencies": {"sitemap\xfe": "1"}}'},
    "npm-broken": {"package.json": '{"dependencies": {"next-sitemap": "^4"}'},
    "gem": {"Gemfile": "gem 'rails'\n  gem \"sitemap_generator\"\n"},
    "gem-commented": {"Gemfile": "# gem 'sitemap_generator'\ngem 'rails'\n"},
    "composer": {"composer.json": '{"require": {"spatie/laravel-sitemap": "^7"}}'},
    "composer-craft": {"composer.json": '{"require": {"nystudio107/craft-seomatic": "^4"}, "require-dev": null}'},
    "requirements": {"requirements.txt": "django==5.0\n  django-sitemap>=1.0\n-r base.txt\n"},
    "requirements-marker": {"requirements.txt": "# sitemap later\nfoo-sitemap ; python_version>'3'\n"},
    "wordpress": {"wp-content/plugins/wordpress-seo/x.php": "x"},
    "craft-config": {"config/seomatic.php": "x"},
    "hugo": {"hugo.toml": "x"},
    "hugo-config-not-hugo": {"config.yaml": "x"},
    "jekyll": {"_config.yml": "plugins:\n  - jekyll-sitemap\n"},
    "gatsby-comment": {"gatsby-config.js": "// gatsby-plugin-sitemap\nmodule.exports = {}\n"},
    "astro": {"astro.config.mjs": "import sitemap from '@astrojs/sitemap'\n"},
    "nuxt-block-comment": {"nuxt.config.ts": "/* sitemap */ export default { url: 'https://x/sitemap' }\n"},
    "svelte-eleventy": {"eleventy.config.cjs": "module.exports = (c) => c.addPlugin(require('sitemap'))\n"},
    "ghost": {"content/themes/casper/index.hbs": "x"},
    "drupal": {"modules/contrib/simple_sitemap/x.module": "x"},
    "oversized": {"public/robots.txt": "User-agent: *\n" + "#" * (2 << 20), "dist/robots.txt": "#\n",
                  "package.json": '{"dependencies": {"next-sitemap": "1"}, "x": "' + "y" * (2 << 20) + '"}'},
}


def build_well_known(root):
    corpora = {f"wk-{name}": tree(root / f"wk-{name}", files, WELL_KNOWN_ON) for name, files in WELL_KNOWN_STATIC.items()}
    corpora["wk-hugo-stack"] = tree(root / "wk-hugo-stack", {"config.toml": "x"}, WELL_KNOWN_ON.replace("stack: static", "stack: hugo"))
    if os.name == "nt":
        return corpora
    special = tree(root / "wk-special", {"real/robots.txt": GOOD["robots.txt"], "dist/robots.txt": GOOD["robots.txt"],
                                         "outside/robots.ts": "x", "elsewhere/app/sitemap.ts": "x",
                                         "src/app/robots.ts": "x", "src/routes/locked/sitemap.ts": "x"}, WELL_KNOWN_ON)
    for d in ("public", "static", "pages"):
        (special / d).mkdir()
    os.symlink("../real/robots.txt", special / "public" / "robots.txt")
    os.mkfifo(special / "static" / "robots.txt")
    write(special, "web/robots.txt", GOOD["robots.txt"], 0o000)
    os.symlink(special / "elsewhere" / "app", special / "app", target_is_directory=True)
    os.symlink("../../outside/robots.ts", special / "src" / "app" / "a.ts")
    os.mkfifo(special / "pages" / "sitemap.xml.js")
    (special / "src" / "routes" / "locked").chmod(0o000)
    corpora["wk-special"] = special
    linked = tree(root / "wk-linked-apps", {"elsewhere/web/public/robots.txt": GOOD["robots.txt"]}, WELL_KNOWN_ON)
    (linked / "apps").mkdir()
    os.symlink(linked / "elsewhere" / "web", linked / "apps" / "web", target_is_directory=True)
    corpora["wk-linked-apps"] = linked
    return corpora


KOBO_FOOTER = ('<ul>\n  <li><a href="https://www.kobo.com/termsofuse?style=onestore&amp;store=CA">Terms of Use</a></li>\n'
               '  <li><a href="https://authorize.kobo.com/terms/privacypolicy">Privacy Policy</a></li>\n</ul>')
LEGAL_FILES = {"app/privacy/page.tsx": "export default function P() {}", "app/terms/page.tsx": "export default function T() {}"}
ICON_LINKS = '<head><link rel="icon" href="/brand/mark.svg"><link rel="apple-touch-icon" href="/a.png"></head>'


def stack_config(stack, extra=""):
    return CONFIG.replace("stack: static", f"stack: {stack}") + extra


MAIN_LAYOUT = "checks:\n  seoMeta:\n    mainLayout: {}\n"

# (files, stack, extra config) for the favicon, error page and legal page
# checks, read from the project alone.
PAGES_STATIC = {
    "fav-public-ico": ({"public/favicon.ico": "x"}, "static", ""),
    "fav-full-set": ({"public/favicon.ico": "x", "public/apple-touch-icon.png": "x", "public/site.webmanifest": "{}"}, "static", ""),
    "fav-icon-dirs": ({"static/assets/images/favicon.png": "x", "web/favicons/apple-icon.webp": "x",
                       "dist/favicon/manifest.json": "{}"}, "static", ""),
    "fav-root-files": ({"icon.svg": "x", "apple-touch-icon.jpg": "x", "manifest.json": "{}"}, "static", ""),
    "fav-root-manifest-ts": ({"manifest.ts": "x", "src/favicon.ico": "x"}, "angular", ""),
    "fav-next-generated": ({"app/(site)/icon.tsx": "x", "app/apple-icon.v2.jsx": "x", "src/app/m/Manifest.TSX": "x"}, "next", ""),
    "fav-next-not-generated": ({"app/icons.tsx": "x", "app/apple-icon.png.bak": "x", "app/node_modules/x/icon.tsx": "x",
                                "app/manifest.json.ts.map": "x"}, "next", ""),
    "fav-next-metadata": ({"app/layout.tsx": "export const metadata = { icons: { icon: '/b.svg', apple: '/a.png' } }\n",
                           "app/manifest.ts": "x"}, "next", ""),
    "fav-next-metadata-string": ({"src/app/layout.jsx": "export const metadata = { icons: ['/b.png'] }\n"}, "next", ""),
    "fav-next-metadata-commented": ({"app/layout.tsx": "// icons: { icon: '/x', apple: '/y' }\n/* icons: '/z' */\n"}, "next", ""),
    "fav-declared-link": ({"templates/_layout.twig": '<link href="/brand/mark.svg" rel="icon shortcut">\n{# apple-touch-icon #}'}, "craft", ""),
    "fav-declared-commented": ({"src/index.html": '<html><head><!-- <link rel="icon" href="favicon.ico"> --></head></html>'}, "angular", ""),
    "fav-rails-tag": ({"app/views/layouts/application.html.erb": "<head><%= favicon_link_tag 'x.png' %>"
                       "<link rel=\"apple-touch-icon\" href=\"/a.png\"></head>"}, "rails", ""),
    "fav-sveltekit": ({"src/app.html": '<head><link rel="icon" href="%sveltekit.assets%/brand.png" /></head>'}, "svelte", ""),
    "fav-monorepo": ({"apps/web/app/favicon.ico": "x", "packages/ui/src/app/layout.tsx": "export const metadata = { icons: { apple: '/a' } }",
                      "services/api/app/manifest.js": "x"}, "next", ""),
    "fav-monorepo-layout": ({"apps/site/src/app/layout.js": "<link rel='shortcut icon' href='/x'>"}, "next", ""),
    "fav-main-layout": ({"views/base.html": ICON_LINKS}, "node", MAIN_LAYOUT.format("views/base.html")),
    "fav-main-layout-missing": ({}, "node", MAIN_LAYOUT.format("views/none.html")),
    "err-rails": ({"public/404.html": "x", "public/422.html": "x"}, "rails", ""),
    "err-laravel-404-only": ({"resources/views/errors/404.blade.php": "x"}, "laravel", ""),
    "err-next-app": ({"app/not-found.tsx": "x", "app/global-error.jsx": "x"}, "next", ""),
    "err-next-monorepo": ({"apps/web/src/app/not-found.tsx": "x", "packages/a/pages/_error.js": "x",
                           "services/b/app/global-error.ts": "x"}, "next", ""),
    "err-react-monorepo": ({"apps/web/src/pages/404.jsx": "x"}, "react", ""),
    "err-static-monorepo": ({"apps/web/src/pages/404.jsx": "x"}, "static", ""),
    "err-remix": ({"app/routes/$.tsx": "x"}, "remix", ""),
    "err-nuxt": ({"error.vue": "x"}, "nuxt", ""),
    "err-svelte": ({"src/routes/+error.svelte": "x"}, "svelte", ""),
    "err-wordpress": ({"404.php": "x"}, "wordpress", ""),
    "err-django-none": ({"templates/500.html": "x"}, "django", ""),
    "err-craft": ({"templates/errors/404.html": "x", "templates/500.twig": "x"}, "craft", ""),
    "err-hugo": ({"layouts/404.html": "x"}, "hugo", ""),
    "err-jekyll": ({"_pages/404.md": "x"}, "jekyll", ""),
    "err-eleventy": ({"src/404.njk": "x"}, "eleventy", ""),
    "err-gatsby": ({"src/pages/404.tsx": "x"}, "gatsby", ""),
    "err-astro": ({"src/pages/404.md": "x", "src/pages/500.astro": "x"}, "astro", ""),
    "err-ghost": ({"content/themes/casper/error-404.hbs": "x"}, "ghost", ""),
    "err-drupal": ({"web/themes/custom/theme/templates/page--404.html.twig": "x"}, "drupal", ""),
    "err-php-500-only": ({"public/errors/500.php": "x"}, "php", ""),
    "err-node-templates": ({"templates/404.html": "x", "static/500.html": "x"}, "node", ""),
    "err-web-root-errors-dir": ({"web/errors/404.twig": "x", "build/500.erb": "x"}, "unknown", ""),
    "err-top-level": ({"404.htm": "x"}, "static", ""),
    "err-vite-none": ({}, "vite", ""),
    "err-react-none": ({}, "react", ""),
    "err-angular-none": ({}, "angular", ""),
    "legal-app-router": (LEGAL_FILES, "next", ""),
    "legal-path-files": ({"src/pages/privacy.tsx": "x", "pages/terms-of-service.vue": "x"}, "next", ""),
    "legal-ext-variants": ({"resources/views/privacy-policy.blade.php": "x", "public_html/legal/tos.html.erb": "x"}, "laravel", ""),
    "legal-walked": ({"content/blog/legal/Privacy-Policy.md": "x", "src/routes/(legal)/tos/page.svelte": "x"}, "svelte", ""),
    "legal-walk-skips": ({"src/vendor/privacy.html": "x", "app/node_modules/terms.js": "x", "views/dist/privacy.md": "x",
                          "templates/build/eula.twig": "x", "src/hooks/usePrivacy.ts": "x", "app/privacy-settings.tsx": "x"}, "next", ""),
    "legal-page-dirs": ({"app/(marketing)/our-privacy/page.mdx": "x", "src/app/eula/page.js": "x"}, "next", ""),
    "legal-craft-include": ({"templates/_layout.twig": "<body>{% block content %}{% endblock %}{% include 'globals/_footer' %}</body>",
                             "templates/globals/_footer.twig": KOBO_FOOTER}, "craft", MAIN_LAYOUT.format("templates/_layout.twig")),
    "legal-conventional-layout": ({"templates/_layout.twig": '{% include "globals/_footer.twig" with { site: 1 } %}',
                                   "templates/globals/_footer.twig": KOBO_FOOTER}, "craft", ""),
    "legal-blade-dotted": ({"resources/views/layouts/app.blade.php": "<body>@include('partials.footer')</body>",
                            "resources/views/partials/footer.blade.php": '<a href="/privacy-policy">P</a><a href="/terms">T</a>'},
                           "laravel", MAIN_LAYOUT.format("resources/views/layouts/app.blade.php")),
    "legal-rails-render": ({"app/views/layouts/application.html.erb": "<%= render 'shared/footer' %>",
                            "app/views/shared/_footer.html.erb": '<a href="/terms.html">T</a><a href="/privacy.php">P</a>'}, "rails", ""),
    "legal-three-hops": ({"templates/_layout.twig": "{% include 'a' %}", "templates/a.twig": "{% include 'b' %}",
                          "templates/b.twig": "{% include 'c' %}", "templates/c.twig": '<a href="/privacy">P</a><a href="/terms">T</a>'},
                         "craft", ""),
    "legal-four-hops": ({"templates/_layout.twig": "{% include 'a' %}", "templates/a.twig": "{% include 'b' %}",
                         "templates/b.twig": "{% include 'c' %}", "templates/c.twig": "{% include 'd' %}",
                         "templates/d.twig": '<a href="/privacy">P</a><a href="/terms">T</a>'}, "craft", ""),
    "legal-dynamic-include": ({"templates/_layout.twig": '{% include "globals/" ~ handle ~ "_footer" %}{% include partialName %}'
                                                         "{% include '../../../etc/passwd' %}{% include '*' %}"}, "craft", ""),
    "legal-include-cap": ({"templates/_layout.twig": "".join(f"{{% include 'p{i}' %}}" for i in range(70)) + "{% include 'zz' %}",
                           **{f"templates/p{i}.twig": "x" for i in range(70)},
                           "templates/zz.twig": '<a href="/privacy">P</a><a href="/terms">T</a>'}, "craft", ""),
    "legal-file-cap": ({"templates/_layout.twig": "".join(f"{{% include 'p{i}' %}}" for i in range(45)),
                        **{f"templates/p{i}.twig": "x" for i in range(39)},
                        "templates/p39.twig": '<a href="/privacy">P</a>', "templates/p40.twig": '<a href="/terms">T</a>'}, "craft", ""),
    "legal-footer-partial": ({"footer.php": '<a href="/privacy">P</a>\n  # <a href="/terms">T</a>\n// <a href="/terms">T</a>'}, "php", ""),
    "legal-hash-brace": ({"footer.php": '#{ "/terms" }\n<a href="/privacy">P</a>'}, "php", ""),
    "legal-index-html": ({"public/index.html": "<footer><a href='/legal/privacy-policy'>x</a> <a href='/terms-of-service'>y</a></footer>"},
                         "vite", ""),
    "legal-one-of-two": ({"app/privacy/page.tsx": "x"}, "next", ""),
}


def build_pages(root):
    corpora = {f"pg-{name}": tree(root / f"pg-{name}", files, stack_config(stack, extra))
               for name, (files, stack, extra) in PAGES_STATIC.items()}
    if os.name == "nt":
        return corpora
    special = tree(root / "pg-special", {"elsewhere/web/app/favicon.ico": "x", "real/privacy.tsx": "x",
                                         "app/locked/icon.tsx": "x", "real/404.html": "x"}, stack_config("next"))
    (special / "apps").mkdir()
    os.symlink(special / "elsewhere" / "web", special / "apps" / "web", target_is_directory=True)
    os.symlink("../real/privacy.tsx", special / "app" / "privacy.tsx")
    os.symlink("real/404.html", special / "404.html")
    (special / "src" / "pages").mkdir(parents=True)
    os.mkfifo(special / "src" / "pages" / "terms.tsx")
    (special / "app" / "locked").chmod(0o000)
    corpora["pg-special"] = special
    walked = tree(root / "pg-walk-symlinks", {"outside/terms.md": "x", "outside/sub/apple-icon.tsx": "x"}, stack_config("next"))
    (walked / "content").mkdir()
    os.symlink("../outside/terms.md", walked / "content" / "terms.md")
    os.symlink(walked / "outside" / "sub", walked / "content" / "sub", target_is_directory=True)
    os.symlink(walked / "outside" / "sub", walked / "app", target_is_directory=True)
    corpora["pg-walk-symlinks"] = walked
    return corpora


def site_config(production="", staging=""):
    urls = "".join(f"  {k}: {v}\n" for k, v in (("staging", staging), ("production", production)) if v)
    return WELL_KNOWN_ON + "urls:\n" + urls


def build_site(root, site):
    corpora = {f"site-{case}": tree(root / f"site-{case}", {}, site_config(site.url(case))) for case in site.cases}
    pairs = {
        "unreachable": ({}, site.dead_url, ""),
        "trailing-slash": ({}, site.url("present") + "/", ""),
        "staging-down-prod-up": ({}, site.url("present"), site.dead_url),
        "staging-absent-prod-up": ({}, site.url("present"), site.url("absent")),
        "staging-up-prod-absent": ({}, site.url("absent"), site.url("present")),
        "staging-blocked-prod-absent": ({}, site.url("absent"), site.url("blocked")),
        "staging-blocked-prod-errors": ({}, site.url("server-error-files"), site.url("unauthorized-files")),
        "both-down": ({}, site.dead_url, site.dead_url + "/"),
        "same-url-twice": ({}, site.url("absent"), site.url("absent") + "/"),
        "staging-only": ({}, "", site.url("present")),
        "static-not-served": ({"public/robots.txt": GOOD["robots.txt"], "dist/sitemap.xml": GOOD["sitemap.xml"],
                               "public/.well-known/llms.txt": GOOD["llms.txt"], "ads.txt": GOOD["ads.txt"],
                               "out/humans.txt": GOOD["humans.txt"]}, site.url("absent"), ""),
        "static-site-blocked": ({f"public/{n}": b for n, b in GOOD.items()}, site.url("blocked"), ""),
        "static-site-down": ({f"public/{n}": b for n, b in GOOD.items()}, site.dead_url, ""),
        "static-site-catchall": ({f"public/{n}": b for n, b in GOOD.items()}, site.url("catchall-html"), ""),
        "rejected-site-present": ({f"dist/{n}": HTML_PAGE for n in GOOD}, site.url("present"), ""),
        "rejected-site-absent": ({f"dist/{n}": HTML_PAGE for n in GOOD}, site.url("absent"), ""),
        "rejected-site-down": ({f"dist/{n}": HTML_PAGE for n in GOOD}, site.dead_url, ""),
        "generated-site-absent": ({"app/robots.ts": "x", "app/sitemap.ts": "x", "app/llms.txt/route.ts": "x"}, site.url("absent"), ""),
        "generated-site-blocked": ({"app/robots.ts": "x", "app/sitemap.ts": "x", "app/llms.txt/route.ts": "x"}, site.url("blocked"), ""),
        "legal-source-site-absent": (LEGAL_FILES, site.url("absent"), ""),
        "legal-source-site-blocked": (LEGAL_FILES, site.url("blocked"), ""),
        "legal-source-site-down": (LEGAL_FILES, site.dead_url, ""),
        "legal-source-site-varying": (LEGAL_FILES, site.url("varying-html-real-files"), ""),
        "legal-half-site-half-source": ({"app/terms/page.tsx": "x"}, site.url("legal-one-page"), ""),
        "legal-staging-privacy-prod-terms": ({}, site.url("legal-one-page"), site.url("legal-late-batch")),
        "legal-linked-site-blocked": ({"footer.html": '<a href="/privacy">P</a><a href="/terms">T</a>'}, site.url("blocked"), ""),
        "fav-static-site-blocked": ({"public/favicon.ico": "x"}, site.url("blocked"), ""),
        "fav-static-site-down": ({"public/favicon.ico": "x"}, site.dead_url, ""),
        "fav-static-site-home": ({"public/favicon.ico": "x"}, site.url("icon-only-home"), ""),
        "fav-staging-down-prod-icons": ({}, site.url("icons-home"), site.dead_url),
        "err-static-site-down": ({"404.html": "x"}, site.dead_url, ""),
        "err-500-only-site-custom": ({"500.html": "x"}, site.url("html-404"), ""),
        "err-staging-blocked-prod-stock": ({}, site.url("error-stock-nginx"), site.url("blocked")),
        "err-staging-stock-prod-custom": ({}, site.url("html-404"), site.url("error-stock-bare")),
    }
    for name, (files, production, staging) in pairs.items():
        corpora[f"site-{name}"] = tree(root / f"site-{name}", files, site_config(production, staging))
    return corpora


SECURITY_ON = CONFIG + "checks:\n  security:\n    enabled: true\n"
NET_SITE_CASES = ["absent", "blocked", "challenge", "server-error-home", "redirect-home", "catchall-html",
                  "varying-text", "html-404", "legal-nonce-shell", "legal-off-site", "legal-login-wall"]
HEALTH_BLOCKS = {
    "strict-missing": ("headers-all", "enabled: true\n    path: /healthz"),
    "strict-found": ("health-healthz-204", "enabled: true\n    path: /healthz"),
    "strict-auth": ("health-auth", "enabled: true\n    path: /health"),
    "strict-no-slash": ("health-healthz-204", "enabled: true\n    path: '  healthz '"),
    "strict-catchall": ("catchall-html", "enabled: true\n    path: /healthz"),
    "strict-blocked": ("blocked", "enabled: true\n    path: /healthz"),
    "unset-path": ("health-custom", "path: /internal/up"),
    "unset-missing": ("health-json", "path: /missing"),
    "disabled-legacy": ("health-json", "enabled: false\n    path: /health"),
    "enabled-no-path": ("health-status-text", "enabled: true"),
}
# Production URLs no engine may dial: a private address is refused before
# any packet, and an invalid URL fails before a name lookup. A URL without
# "://" gains https:// on load, so it would reach a real host and has no
# corpus. www_redirect is ignored on an IP address, where it would look up
# www.<address> (see known_differences.json).
NO_WWW = "ignore:\n  - www_redirect\n"
OFFLINE_URLS = {
    "private-https": ("https://10.255.255.1", NO_WWW),
    "private-http": ("http://10.255.255.1", NO_WWW),
    "private-v6": ("https://[fd00::1]:8443", NO_WWW),
    "private-mapped": ("https://[::ffff:192.168.1.1]", NO_WWW),
    "private-ftp": ("ftp://10.0.0.1", NO_WWW),
    "private-port": ("https://10.0.0.1:99999", NO_WWW),
    "private-no-scheme": ("10.0.0.1:443", NO_WWW),
    "space-in-host": ("https://exa mple.com", ""),
}


def net_config(production="", staging="", extra=""):
    urls = "".join(f"  {k}: {v}\n" for k, v in (("staging", staging), ("production", production)) if v)
    return SECURITY_ON + extra + "urls:\n" + urls


def build_network(root, site):
    cases = [c for c in site.cases if c.startswith(("headers-", "health-", "home-"))] + NET_SITE_CASES
    pairs = {f"net-{c}": (site.url(c), "") for c in cases}
    pairs.update({
        "net-tls-headers": (site.tls_url("headers-all"), ""),
        "net-tls-health": (site.tls_url("health-json"), ""),
        "net-tls-localhost": (site.tls_url("headers-weak-csp").replace("127.0.0.1", "localhost"), ""),
        "net-tls-staging": (site.url("headers-all"), site.tls_url("headers-none")),
        "net-staging-down": (site.url("headers-all"), site.dead_url),
        "net-staging-bare": (site.url("headers-all"), site.url("headers-none")),
        "net-staging-weak-prod-bare": (site.url("headers-none"), site.url("headers-weak-csp")),
        "net-staging-only": ("", site.url("headers-invalid")),
        "net-prod-blocked-staging-ok": (site.url("blocked"), site.url("headers-all")),
        "net-prod-down-staging-bare": (site.dead_url, site.url("headers-none")),
        "net-both-down": (site.dead_url, site.dead_url),
        "net-prod-health-staging-down": (site.url("health-json"), site.dead_url),
        "net-staging-health-prod-none": (site.url("headers-none"), site.url("health-api")),
    })
    corpora = {name: tree(root / name, {}, net_config(prod, staging)) for name, (prod, staging) in pairs.items()}
    for name, (case, block) in HEALTH_BLOCKS.items():
        checks = f"checks:\n  healthEndpoint:\n    {block}\n"
        corpora[f"net-health-{name}"] = tree(root / f"net-health-{name}", {}, CONFIG + checks + f"urls:\n  production: {site.url(case)}\n")
    for name, (production, extra) in OFFLINE_URLS.items():
        corpora[f"net-{name}"] = tree(root / f"net-{name}", {}, net_config(f'"{production}"', extra=extra))
    return corpora


KEY = "0123456789abcdef0123456789abcdef"
OTHER_KEY = KEY[::-1]


def index_now_config(key=KEY, production="", staging="", extra=""):
    urls = "".join(f"  {k}: {v}\n" for k, v in (("staging", staging), ("production", production)) if v)
    return CONFIG + extra + f'checks:\n  indexNow:\n    enabled: true\n    key: "{key}"\n' + ("urls:\n" + urls if urls else "")


IN_JOB = {"app/jobs/index_now_job.rb": "class IndexNowJob; end\n"}
INDEX_NOW_SOURCE = {
    **{f"key-{r or 'top'}": {f"{r}/{KEY}.txt".lstrip("/"): KEY + "\n"} for r in ("public", "static", "web", "www", "dist", "build", "_site", "out", "")},
    "key-well-known": {f"build/.well-known/{KEY}.txt": f"  {KEY}  "},
    "key-wrong-content": {f"public/{KEY}.txt": "something else"},
    "key-other-hex": {f"www/{OTHER_KEY}.txt": OTHER_KEY, f"www/{'f' * 32}.txt": "x"},
    "key-hex-order": {f"public/{'b' * 32}.txt": "b" * 32, f"public/{'a' * 32}.txt": "a" * 32, f"static/{'0' * 32}.txt": "0" * 32},
    "key-hex-upper": {f"public/{'A' * 32}.txt": "A" * 32},
    "key-hex-dir": {f"public/{'c' * 32}.txt/x": "x"},
    "rails-service": {"app/services/indexnow_service.rb": "x"},
    "laravel-job": {"app/Jobs/IndexNowJob.php": "x"},
    "django": {"indexnow.py": "x"},
    "phoenix": {"lib/shop_web/services/index_now.ex": "x", "lib/a_web/other.ex": "x"},
    "express": {"src/services/indexnow.ts": "x"},
    "aspnet": {"Services/IndexNowService.cs": "x"},
    "controller-live": {"app/controllers/seo_controller.rb": "def key\n  render plain: IndexNow.key\nend\n",
                        "app/controllers/a_controller.rb": "# indexnow later\n"},
    "controller-commented": {"app/Http/Controllers/SeoController.php": "<?php // index_now soon\n/* IndexNow */\n"},
    "controller-subdir": {"app/controllers/admin/index_now.rb": "IndexNow"},
    "routes-live": {"routes/web.php": "<?php Route::get('/indexnow', fn () => 1);\n"},
    "routes-commented": {"config/urls.py": "# path('indexnow', key)\n", "urls.py": "urlpatterns = []\n"},
    "env-set": {".env.local": f"INDEXNOW_KEY={KEY}\n"},
    "env-export-quoted": {".env.production": f"  export INDEXNOW_KEY = \"{KEY}\"\n"},
    "env-empty": {".env": "INDEXNOW_KEY=\nINDEXNOW_KEY= # none\n", ".env.example": "INDEXNOW_KEY=''\n"},
    "env-other-file": {".env.staging": f"INDEXNOW_KEY={KEY}\n"},
    "next-route": {"app/[key].txt/route.ts": "x"},
    "remix-route": {"app/routes/$key[.]txt.tsx": "x"},
    "nuxt-api": {"server/api/indexnow.js": "x"},
    "gem": {"Gemfile": "source 'https://rubygems.org'\ngem 'index_now'\n"},
    "gem-commented": {"Gemfile": "# gem 'indexnow'\n"},
    "npm": {"package.json": '{"devDependencies": {"@acme/index-now": "1"}}'},
    "npm-description": {"package.json": '{"description": "IndexNow pings", "dependencies": {}}'},
    "composer": {"composer.json": '{"require": {"vendor/craft-IndexNow": "^1"}}'},
    "source-go": {"internal/web/handlers.go": f'package web\nconst k = "{KEY}"\n', "internal/web/catalog.go": "// IndexNow\n"},
    "source-commented": {"cmd/x.go": f"// mux.Handle(\"/{KEY}.txt\")\n", "lib/k.rb": f"# KEY = '{KEY}'\n",
                         "src/k.ts": f"/* {KEY} */\n"},
    "source-skipped-dirs": {f"src/{d}/k.js": f"const k = '{KEY}'\n" for d in ("node_modules", "vendor", "testdata", ".git")},
    "source-other-ext": {"app/k.txt": KEY, "lib/k.jsx": KEY, "server/K.PY": f"K = '{KEY}'\n"},
    "nothing": {},
}
STRIPE_ENV = "STRIPE_SECRET_KEY=" + "sk_" + "test_fixture\nSTRIPE_WEBHOOK_SECRET=" + "whsec_" + "fixture\n"
STRIPE_INIT = {".env": STRIPE_ENV, "src/pay.js": "const stripe = new Stripe(key)\n"}
STRIPE_SOURCE = {
    "nothing": {},
    "env-only": {".env": STRIPE_ENV},
    "init-only": {"src/pay.js": "const stripe = new Stripe(key)\n"},
    "all-keys": {".env": STRIPE_ENV + "STRIPE_PUBLISHABLE_KEY=" + "pk_" + "test_fixture\n", "src/pay.js": "require('stripe')\n"},
    "documented": {".env.example": "STRIPE_SECRET_KEY=\nSTRIPE_KEY=\n", ".env.sample.local": "STRIPE_WEBHOOK_SECRET=x\n",
                   "app/pay.py": "stripe.api_key = os.environ['K']\n"},
    "placeholder": {".env": "STRIPE_SECRET=your_key_here\n", ".env.local": "STRIPE_API_KEY=${STRIPE}\n",
                    "lib/pay.rb": "Stripe.api_key = ENV['K']\n"},
    "cashier-names": {".env": "STRIPE_KEY=pk\nSTRIPE_SECRET=sk\n", "composer.json": '{"require": {"laravel/cashier": "^15"}}'},
    "prefixed-publishable": {".env": STRIPE_ENV + "VITE_STRIPE_PUBLIC_KEY=pk\n", "go.mod": "require github.com/stripe/stripe-go/v82 v82.0.0\n"},
    "longer-names": {".env": "STRIPE_SECRET_KEY_OLD=sk\nMY_STRIPE_SECRET_KEY=sk\n# STRIPE_SECRET_KEY=sk\nSTRIPE_SECRET_KEY\n"},
    "unterminated-quote": {".env": "STRIPE_SECRET_KEY=\"sk\n", "src/a.ts": "import Stripe from 'stripe'\n"},
    "gemfile": {".env": STRIPE_ENV, "Gemfile": "gem 'pay'\n"},
    "gemfile-commented": {".env": STRIPE_ENV, "Gemfile": "# gem 'stripe'\n"},
    "gemfile-lock": {".env": STRIPE_ENV, "Gemfile.lock": "GEM\n  specs:\n    stripe (12.1.0)\n"},
    "npm-scoped": {".env": STRIPE_ENV, "package.json": '{"dependencies": {"@stripe/stripe-js": "^4"}}'},
    "npm-description": {".env": STRIPE_ENV, "package.json": '{"description": "Stripe: payments", "dependencies": {}}'},
    "requirements": {".env": STRIPE_ENV, "requirements.txt": "dj-stripe>=2\n"},
    "pyproject": {".env": STRIPE_ENV, "pyproject.toml": '[project]\ndescription = "stripe = yes"\ndependencies = ["stripe>=9"]\n'},
    "pyproject-prose": {".env": STRIPE_ENV, "pyproject.toml": '[project]\ndescription = "uses stripe"\nname = "stripe"\n'},
    "pipfile": {".env": STRIPE_ENV, "Pipfile": "[packages]\nstripe = '*'\n"},
    "php-client": {".env": STRIPE_ENV, "src/Pay.php": "<?php $c = new \\Stripe\\StripeClient($k);\n"},
    "ruby-hash-comment": {".env": STRIPE_ENV, "app/pay.rb": "# Stripe.api_key = k\n", "src/x.js": "#!/usr/bin/env node\n"},
    "js-hash-line": {".env": STRIPE_ENV, "src/pay.js": "#!/usr/bin/env node\n# Stripe(k)\n"},
    "todo-comment": {".env": STRIPE_ENV, "src/pay.go": "// TODO: call Stripe() here\n/* stripe.Key = k */\n"},
    "dependency-trees": {".env": STRIPE_ENV, "node_modules/stripe/index.js": "new Stripe(k)\n",
                         "vendor/stripe/x.go": "stripe.Key = k\n", "src/a_vendor_x.go": "package a\n"},
    "env-symlink": {"real.env": STRIPE_ENV, "src/pay.js": "Stripe(k)\n"},
}


def stripe_config(url=None, production="", declared=True, extra=""):
    block = "checks:\n  stripeWebhook:\n    enabled: true\n" + (f'    url: "{url}"\n' if url is not None else "")
    services = "services:\n  stripe:\n    declared: true\n" if declared else ""
    urls = f"urls:\n  production: {production}\n" if production else ""
    return CONFIG + extra + block + services + urls


def build_index_now_stripe(root, site):
    """IndexNow and Stripe: offline source cases, and the fixture site
    answering the key probe and the webhook URL every way it can."""
    corpora = {}

    def add(name, files, config):
        corpora[name] = tree(root / name, files, config)
        return corpora[name]

    for name, files in INDEX_NOW_SOURCE.items():
        add(f"in-{name}", files, index_now_config())
    add("in-no-key", {}, index_now_config(key=""))
    add("in-no-key-hex", {f"out/{OTHER_KEY}.txt": OTHER_KEY}, index_now_config(key=""))
    add("in-escaped-key-file", {"public/a b#c.txt": "a b#c"}, index_now_config(key="a b#c"))
    add("in-disabled", {}, CONFIG + "checks:\n  indexNow:\n    enabled: false\n    key: x\n")
    add("in-ignored", {}, index_now_config(extra="ignore: [indexnow]\n"))
    url = site.url
    live = {
        "served": (IN_JOB, url("key-served"), ""),
        "bom-spaced": ({}, url("key-bom-spaced"), ""),
        "wrong": ({}, url("key-wrong"), ""),
        "redirected": ({}, url("key-redirected"), ""),
        "to-dead": (IN_JOB, url("key-to-dead"), ""),
        "challenge": (IN_JOB, url("key-challenge"), ""),
        "challenge-title": ({}, url("key-challenge-title"), ""),
        "padded": ({}, url("key-padded"), ""),
        "gone": ({}, url("key-gone"), ""),
        "rate-limited": ({}, url("key-rate-limited"), ""),
        "rate-limited-source": (IN_JOB, url("key-rate-limited"), ""),
        "absent": ({}, url("absent"), ""),
        "absent-with-job": (IN_JOB, url("absent"), ""),
        "absent-with-file": ({f"public/{KEY}.txt": KEY}, url("absent"), ""),
        "catchall": ({}, url("catchall-text"), ""),
        "blocked": ({}, url("blocked"), ""),
        "blocked-with-job": (IN_JOB, url("blocked"), ""),
        "home-challenge": ({}, url("challenge"), ""),
        "server-error": ({}, url("server-error-home"), ""),
        "down": ({}, site.dead_url, ""),
        "down-with-file": ({f"public/{KEY}.txt": KEY}, site.dead_url, ""),
        "staging-absent-prod-served": ({}, url("key-served"), url("absent")),
        "staging-served-prod-absent": ({}, url("absent"), url("key-served")),
        "staging-blocked-prod-absent": ({}, url("absent"), url("blocked")),
        "staging-challenge-prod-blocked": ({}, url("blocked"), url("key-challenge")),
        "staging-challenge-prod-wrong": ({}, url("key-wrong"), url("key-challenge-title")),
        "staging-down-prod-served": ({}, url("key-served") + "/", site.dead_url),
        "staging-only": ({}, "", url("key-served")),
        "same-url-twice": ({}, url("key-served"), url("key-served") + "/"),
    }
    for name, (files, production, staging) in live.items():
        add(f"in-site-{name}", files, index_now_config(production=production, staging=staging))
    add("in-site-escaped", {}, index_now_config(key="a b?c/d#e", production=url("key-escaped")))
    add("in-site-no-key", {}, index_now_config(key="", production=url("key-served")))

    for name, files in STRIPE_SOURCE.items():
        add(f"stripe-{name}", files, stripe_config())
    os.symlink("real.env", corpora["stripe-env-symlink"] / ".env")
    add("stripe-not-declared", STRIPE_INIT, stripe_config(declared=False))
    add("stripe-ignored", STRIPE_INIT, stripe_config(extra="ignore: [stripe]\n"))
    add("stripe-webhook-disabled", STRIPE_INIT, CONFIG + "checks:\n  stripeWebhook:\n    enabled: false\n"
        "services:\n  stripe:\n    declared: true\n")
    hooks = {
        "post-only": (url("webhook-post-only") + "/webhooks/stripe", url("absent")),
        "missing": (url("absent") + "/webhooks/stripe", url("absent")),
        "blocked": (url("blocked") + "/webhooks/stripe", url("absent")),
        "server-error": (url("server-error-home") + "/webhooks/stripe", url("absent")),
        "redirect-to-dead": (url("redirects") + "/llms.txt", url("absent")),
        "redirect-to-404": (url("redirects") + "/humans.txt", url("absent")),
        "down": (site.dead_url + "/webhooks/stripe", url("absent")),
        "host-not-configured": (url("webhook-post-only") + "/webhooks/stripe", ""),
        "no-scheme": (url("webhook-post-only").split("://")[1] + "/webhooks/stripe", url("absent")),
        "empty": ("", url("absent")),
        "no-url-key": (None, url("absent")),
    }
    for name, (hook, production) in hooks.items():
        add(f"stripe-webhook-{name}", STRIPE_INIT, stripe_config(url=hook, production=production))
    add("stripe-webhook-failing-project", {}, stripe_config(url=url("absent") + "/x", production=url("absent")))
    return corpora


SERVICE_IDS = re.findall(r'^        id: "(\w+)"', (REPO / "src/engine/catalog_services.rs").read_text(), re.M)
# One env name per service, the way a project names it.
SERVICE_ENV = {
    "paypal": "PAYPAL_CLIENT_ID", "braintree": "BRAINTREE_MERCHANT_ID", "paddle": "PADDLE_API_KEY",
    "lemonsqueezy": "LEMON_SQUEEZY_API_KEY", "sentry": "SENTRY_DSN", "bugsnag": "BUGSNAG_API_KEY",
    "rollbar": "ROLLBAR_ACCESS_TOKEN", "honeybadger": "HONEYBADGER_API_KEY", "datadog": "DD_API_KEY",
    "newrelic": "NEW_RELIC_LICENSE_KEY", "logrocket": "LOGROCKET_APP_ID", "postmark": "POSTMARK_SERVER_TOKEN",
    "sendgrid": "SENDGRID_API_KEY", "mailgun": "MAILGUN_DOMAIN", "aws_ses": "SES_REGION", "resend": "RESEND_API_KEY",
    "mailchimp": "MAILCHIMP_API_KEY", "convertkit": "KIT_FORM_ID", "beehiiv": "BEEHIIV_API_KEY",
    "aweber": "AWEBER_CLIENT_ID", "activecampaign": "AC_API_KEY", "campaignmonitor": "CAMPAIGN_MONITOR_API_KEY",
    "drip": "DRIP_API_TOKEN", "klaviyo": "KLAVIYO_API_KEY", "buttondown": "BUTTONDOWN_API_KEY",
    "plausible": "NEXT_PUBLIC_PLAUSIBLE_DOMAIN", "fathom": "FATHOM_SITE_ID", "umami": "UMAMI_WEBSITE_ID",
    "google_analytics": "GTM_ID", "fullres": "FULLRES_ID", "datafast": "DATAFAST_ID", "posthog": "POSTHOG_KEY",
    "mixpanel": "MIXPANEL_TOKEN", "amplitude": "AMPLITUDE_API_KEY", "segment": "SEGMENT_WRITE_KEY",
    "hotjar": "HOTJAR_ID", "auth0": "AUTH0_DOMAIN", "clerk": "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY",
    "workos": "WORKOS_API_KEY", "firebase": "FIREBASE_PROJECT_ID", "supabase": "SUPABASE_URL",
    "twilio": "TWILIO_ACCOUNT_SID", "slack": "SLACK_BOT_TOKEN", "discord": "DISCORD_WEBHOOK_URL",
    "intercom": "INTERCOM_APP_ID", "crisp": "CRISP_WEBSITE_ID", "redis": "UPSTASH_REDIS_REST_URL",
    "sidekiq": "SIDEKIQ_CONCURRENCY", "rabbitmq": "CLOUDAMQP_URL", "elasticsearch": "ELASTIC_CLOUD_ID",
    "convex": "CONVEX_DEPLOYMENT", "aws_s3": "S3_BUCKET", "cloudinary": "CLOUDINARY_URL",
    "cloudflare": "CF_API_TOKEN", "algolia": "ALGOLIA_APP_ID", "openai": "OPENAI_API_KEY",
    "anthropic": "CLAUDE_API_KEY", "google_ai": "GOOGLE_GENERATIVE_AI_API_KEY", "mistral": "MISTRAL_API_KEY",
    "cohere": "CO_API_KEY", "replicate": "REPLICATE_API_TOKEN", "huggingface": "HF_TOKEN",
    "grok": "XAI_API_KEY", "perplexity": "PPLX_API_KEY", "together_ai": "TOGETHER_AI_KEY",
    "cookieconsent": "COOKIECONSENT_ID", "cookiebot": "COOKIEBOT_CBID", "onetrust": "ONETRUST_DOMAIN_SCRIPT",
    "termly": "TERMLY_ID", "cookieyes": "COOKIEYES_ID", "iubenda": "IUBENDA_SITE_ID",
}
# A dependency per service, by manifest.
SERVICE_DEPS = {
    "package.json": ["@paypal/react-paypal-js", "braintree-web", "@paddle/paddle-js", "@lemonsqueezy/lemonsqueezy.js",
                     "@sentry/nextjs", "rollbar", "logrocket", "@sendgrid/mail", "resend", "@mailchimp/mailchimp_marketing",
                     "convertkit-react", "@beehiiv/sdk", "aweber-api", "activecampaign", "klaviyo-api", "buttondown",
                     "plausible-tracker", "fathom-client", "@umami/node", "fullres", "datafast", "react-ga4",
                     "posthog-js", "mixpanel-browser", "@amplitude/analytics-browser", "@segment/analytics-next",
                     "@hotjar/browser", "@auth0/nextjs-auth0", "@clerk/nextjs", "@workos-inc/node", "firebase",
                     "@supabase/supabase-js", "twilio", "@slack/web-api", "discord.js", "intercom-client",
                     "crisp-sdk-web", "amqplib", "@elastic/elasticsearch", "convex", "@aws-sdk/client-s3", "cloudinary",
                     "wrangler", "algoliasearch", "openai", "@anthropic-ai/sdk", "@google/generative-ai",
                     "@mistralai/mistralai", "cohere-ai", "replicate", "@huggingface/inference", "grok", "perplexity",
                     "together-ai", "vanilla-cookieconsent", "cookiebot-react", "onetrust-sdk", "termly-react",
                     "cookieyes-sdk", "iubenda-react"],
    "composer.json": ["wildbit/postmark-php", "mailgun/mailgun-php", "putyourlightson/craft-amazon-ses", "predis/predis"],
    "Gemfile": ["bugsnag", "honeybadger", "datadog", "newrelic_rpm", "createsend", "getdrip", "sidekiq"],
}
# Source that shows each service wired up, by file.
SERVICE_CODE = {
    "index.html": ['<script src="//www.paypal.com/sdk/js?client-id=x"></script>',
                   '<script src="//cdn.paddle.com/paddle/v2/paddle.js"></script>',
                   '<a href="https://shop.lemonsqueezy.com/buy/x">Buy</a>',
                   '<script src="//js.honeybadger.io/v6.9/honeybadger.min.js"></script>',
                   '<script src="//js-agent.newrelic.com/nr-loader.js"></script>',
                   '<form action="//acme.us1.list-manage.com/subscribe/post"></form>',
                   '<script src="//f.convertkit.com/x.js"></script>', '<iframe src="//embeds.beehiiv.com/x"></iframe>',
                   '<form action="//www.aweber.com/scripts/addlead.pl"></form>',
                   '<script src="//trackcmp.net/visit?actid=1"></script>',
                   '<form action="//acme.createsend.com/t/x"></form>', '<script src="//tag.getdrip.com/1.js"></script>',
                   '<script src="//static.klaviyo.com/onsite/js/klaviyo.js"></script>',
                   '<form action="//buttondown.com/api/emails/embed-subscribe/x"></form>',
                   '<script src="//cdn.usefathom.com/script.js" data-site="ABCDEFGH" defer></script>',
                   '<script defer src="//cloud.umami.is/script.js" data-website-id="abc"></script>',
                   '<script defer src="//datafa.st/js/script.js"></script>',
                   '<script async src="//www.googletagmanager.com/gtag/js?id=G-ABCDEFGH12"></script>',
                   '<script src="//static.hotjar.com/c/hotjar-1.js"></script>',
                   '<script src="//widget.intercom.io/widget/abc"></script>', '<script src="//client.crisp.chat/l.js"></script>',
                   '<img src="//res.cloudinary.com/acme/image/upload/x.jpg">',
                   '<script src="//cdn.cloudflare.com/x.js"></script>',
                   '<script src="//consent.cookiebot.com/uc.js" data-cbid="x"></script>',
                   '<script src="//cdn.cookielaw.org/scripttemplates/otSDKStub.js"></script>',
                   '<script src="//app.termly.io/embed.min.js"></script>',
                   '<script src="//cdn-cookieyes.com/client_data/x/script.js"></script>',
                   '<script src="//cdn.iubenda.com/cs/iubenda_cs.js"></script>'],
    "templates/_layout.twig": ['<script defer data-domain="example.com" src="//plausible.io/js/script.js"></script>'],
    "src/app.js": ["window.fullres ||= { events: [] }", "posthog.init('phc_x', { api_host: 'https://us.i.posthog.com' })",
                   'mixpanel.init("token")', 'analytics.load("WRITE_KEY")', 'amplitude.getInstance().init("key")',
                   'Sentry.init({ dsn: "https://x@o1.ingest.sentry.io/1" })', "Bugsnag.start({ apiKey: 'x' })",
                   "Rollbar.init({ accessToken: 'x' })", "datadogRum.init({ site: 'datadoghq.com' })",
                   "LogRocket.init('a/b')", "const gw = new braintree.BraintreeGateway({})", "CookieConsent.run({})"],
    "src/mail.js": ['fetch("https://api.postmarkapp.com/email")', 'fetch("https://api.sendgrid.com/v3/mail/send")',
                    'fetch("https://app.mailgun.com/v3/messages")', 'const host = "email.ses.amazonaws.com"',
                    'fetch("https://api.resend.com/emails")'],
    "src/notify.js": ['const url = "https://api.twilio.com/2010-04-01/Accounts"', 'fetch("https://hooks.slack.com/services/T/B/x")',
                      'fetch("https://discord.com/api/webhooks/1/x")'],
    "src/auth.js": ['const domain = "https://acme.us.auth0.com/"', 'fetch("https://api.workos.com/sso/authorize")',
                    'const firebaseConfig = { authDomain: "acme.firebaseapp.com" }',
                    'const db = createClient("https://acme.supabase.co", key)'],
    "src/app.tsx": ["import { ClerkProvider } from '@clerk/nextjs'", 'import { api } from "../convex/_generated/api"'],
    "src/infra.js": ['const redis = new Redis("redis://localhost:6379")', 'amqp.connect("amqp://localhost")',
                     "import { Client } from '@elastic/elasticsearch'", 'const url = "https://bucket.s3.amazonaws.com/key"',
                     "import algoliasearch from 'algoliasearch'"],
    "app/jobs/mail_job.rb": ["class MailJob", "  include Sidekiq::Worker", "end"],
    "app/ai.py": ["from openai import OpenAI", "from anthropic import Anthropic", "client = OpenAI()"],
    "src/ai.ts": ['import { GoogleGenerativeAI } from "@google/generative-ai"', 'fetch("https://api.mistral.ai/v1/chat/completions")',
                  'fetch("https://api.cohere.ai/v1/chat")', 'const out = await replicate.run("owner/model")',
                  'fetch("https://huggingface.co/api/models")', 'fetch("https://api.x.ai/v1/chat/completions")',
                  'fetch("https://api.perplexity.ai/chat/completions")', 'fetch("https://api.together.xyz/v1/chat/completions")'],
}


def services_config(ids=None, extra="", stack="static"):
    ids = SERVICE_IDS if ids is None else ids
    return f"projectName: fixture\nstack: {stack}\n" + extra + "services:\n" + "".join(f"  {i}:\n    declared: true\n" for i in ids)


def manifest(name, deps):
    if name == "Gemfile":
        return 'source "https://rubygems.org"\n' + "".join(f'gem "{d}"\n' for d in deps)
    key = "require" if name == "composer.json" else "dependencies"
    return json.dumps({"name": "app", "description": "uses stripe and redis", key: {d: "^1.0" for d in deps}})


def build_services(root):
    """Every service declared, against a project that shows each one a
    different way (or not at all)."""
    corpora = {}
    every = services_config()

    def add(name, files, config=every):
        corpora[name] = tree(root / name, files, config)
        return corpora[name]

    add("svc-nothing", {})
    add("svc-env", {".env": "".join(f"{v}=live-{i}\n" for i, v in enumerate(SERVICE_ENV.values()))})
    add("svc-env-documented", {".env.example": "".join(f"{v}=\n" for v in SERVICE_ENV.values()),
                               ".env": "".join(f"{v}=your_key_here\n" for v in list(SERVICE_ENV.values())[::3]),
                               ".env.local": "# OPENAI_API_KEY=sk-commented\nexport STRIPE_KEY=1\n"})
    add("svc-deps", {name: manifest(name, deps) for name, deps in SERVICE_DEPS.items()})
    add("svc-code", {rel: "\n".join(lines) + "\n" for rel, lines in SERVICE_CODE.items()})
    add("svc-commented", {
        "index.html": "<!-- " + "\n".join(SERVICE_CODE["index.html"]) + " -->\n",
        "src/app.js": "".join(f"// {line}\n" for line in SERVICE_CODE["src/app.js"]),
        "src/mail.js": "/*\n" + "\n".join(SERVICE_CODE["src/mail.js"]) + "\n*/\n",
        "app/ai.py": "".join(f"# {line}\n" for line in SERVICE_CODE["app/ai.py"]),
        "src/sentry.ts": "class A {\n  #x = Sentry.init({})\n}\n",
        "src/sentry.rb": "# Sentry.init do |config|\n"})
    add("svc-files", {
        "apps/web/sentry.client.config.ts": "export {}\n", "config/redis.yml": "url: x\n",
        "config/initializers/sidekiq.rb": "Sidekiq.configure_server {}\n",
        "fly.toml": "[env]\n  mailgun_secret = '$MAILGUN_SECRET'\n",
        "config/mail/x.php": "<?php return ['token' => env('POSTMARK_API_TOKEN')];\n",
        "config/vendor/ses.yml": "AWS_SES_KEY: x\n", "config/node_modules/r.yml": "RESEND_API_KEY: x\n",
        "config/deep/a/b/ses.YAML": "key: $aws_ses_api_key\n",
        "config/big.yml": "pad\n" * (128 * 1024 + 1) + "RESEND_API_KEY: x\n",
        "go.mod": "module x\n\nrequire github.com/getsentry/sentry-go v0.27.0\n"})
    add("svc-sentry-monorepo", {"packages/api/sentry.server.config.js": "export {}\n"},
        services_config(["sentry", "redis", "sidekiq"]))
    add("svc-sentry-manifest", {"requirements.txt": "sentry-sdk==2.0\n", "Gemfile": "gem 'sentry-rails'\n"},
        services_config(["sentry"]))
    add("svc-next-layout", {
        "app/layout.tsx": '<Script src="https://plausible.io/js/script.js" data-domain="x" />\n',
        "dist/index.html": '<script src="https://cdn.usefathom.com/script.js"></script>\n'},
        services_config(stack="next"))
    c = add("svc-coverage", {"src/ok.js": "export const ok = 1\n"})
    for i in range(3):
        write(c, f"src/big{i}.ts", "// pad\n" * 75000)
    write(c, "src/locked.js", "Sentry.init({})\n", 0o000)
    write(c, "locked-dir/a.js", "posthog.init('x')\n")
    (c / "locked-dir").chmod(0o000)
    if hasattr(os, "mkfifo"):
        os.mkfifo(c / "src" / "pipe.js")
    os.symlink(c / "src" / "ok.js", c / "src" / "link.js")
    write(c, "index.html", "<p>" + "x" * (8 << 20) + "</p>\n")
    add("svc-unreachable-url", {"index.html": "\n".join(SERVICE_CODE["index.html"]) + "\n",
                                ".env": "COOKIEYES_ID=live-1\n"},
        services_config(extra="urls:\n  production: http://127.0.0.1:9\n"))
    add("svc-some", {"src/app.js": "posthog.init('x')\n"}, services_config(["posthog", "openai", "redis"]))
    return corpora


PARITY_CONFIG = """projectName: fixture
stack: static
checks:
  license:
    enabled: true
  envParity:
    enabled: true
services:
  resend:
    declared: true
"""


def parity_fixture(path, case, files=0):
    path.mkdir()
    (path / "launchkit.yml").write_text(PARITY_CONFIG)
    (path / ".env.example").write_text("REGION=\n")
    source = "export const region = 'east';\n"
    if case == "broken":
        (path / ".env").write_text("OTHER=east\n")
        source = "console.log('debug');\n"
    else:
        keys = "REGION=east\nRESEND_API_KEY=local-fixture-value\n"
        (path / ".env").write_text(keys)
        (path / ".env.example").write_text("REGION=\nRESEND_API_KEY=\n")
        (path / "LICENSE").write_text("MIT License\n")
    if case == "literal":
        source = "export const help = 'Example: console.log(1)';\n"
    if case == "oversized":
        source = ("// padding for file-size boundary\n" * 85000) + "console.log('debug');\n"
    (path / "app.js").write_text(source)
    for index in range(files):
        (path / f"module{index}.js").write_text(source * 100)


def build_parity(root):
    root.mkdir(parents=True, exist_ok=True)
    corpora = {}
    for case in ("clean", "broken", "literal", "oversized"):
        parity_fixture(root / f"parity-{case}", case)
        corpora[f"parity-{case}"] = root / f"parity-{case}"
    parity_fixture(root / "parity-perf-201", "clean", files=200)
    corpora["parity-perf-201"] = root / "parity-perf-201"
    return corpora


REPO_CHECKS = f"checks:\n  indexNow:\n    enabled: true\n    key: {KEY}\n  stripeWebhook:\n    enabled: true\n"


def build_repos(repos_dir, fetch=True):
    """Without fetch, a repository missing from repos_dir is left out."""
    corpora = {}
    for name, url, sha in REPOS:
        path = repos_dir / name
        if not fetch and not (path / ".git").exists():
            print(f"{'repo-' + name:40} skipped, not in {repos_dir}")
            continue
        if not (path / ".git").exists():
            path.mkdir(parents=True, exist_ok=True)
            for args in (["init", "-q"], ["remote", "add", "origin", url],
                         ["fetch", "-q", "--depth", "1", "origin", sha], ["checkout", "-q", "FETCH_HEAD"]):
                subprocess.run(["git", "-C", str(path), *args], check=True)
        head = subprocess.run(["git", "-C", str(path), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
        if head != sha:
            raise RuntimeError(f"{name}: HEAD {head}, want {sha}")
        write(path, "launchkit.yml", services_config([*SERVICE_IDS, "stripe"], REPO_CHECKS))
        corpora[f"repo-{name}"] = path
    return corpora


# A fixed commit, so the scan and its recorded output stay the same as the repository changes.
SELF_SHA = "7b4868865cb1abe0cd5e5bffe85167a9c72f381c"


def build_self(root, required=False):
    path = root / "self-launchkit"
    if subprocess.run(["git", "-C", str(REPO), "cat-file", "-e", SELF_SHA + "^{commit}"], capture_output=True).returncode:
        if required:
            sys.exit(f"self-launchkit: commit {SELF_SHA[:7]} is not in this clone; fetch it before recording")
        print(f"{'self-launchkit':40} skipped, commit {SELF_SHA[:7]} is not in this clone")
        return {}
    subprocess.run(["git", "clone", "-q", "--no-hardlinks", "--no-checkout", str(REPO), str(path)], check=True)
    subprocess.run(["git", "-C", str(path), "checkout", "-q", SELF_SHA], check=True)
    write(path, "launchkit.yml", CONFIG)
    return {"self-launchkit": path}


def build_config(root, known_too=False):
    """known_too adds the cases known_differences.json lists, which only the
    recorded comparison can judge; their exit codes come from <suite>.rust.json."""
    known = {c for e in json.loads((HERE / "known_differences.json").read_text()) for c in e.get("cases", [])}
    corpora, usage, seen = {}, {}, {True: 0, False: 0}
    for suite in sorted((HERE / "config").glob("*.json")):
        if suite.name.endswith(".rust.json"):
            continue
        rust = json.loads(suite.with_suffix(".rust.json").read_text())
        for name, case in json.loads(suite.read_text()).items():
            go_fetches_urls = "urls" in case.get("yaml", "").lower()
            if "yaml" not in case or go_fetches_urls or (name in known and not known_too):
                continue
            # ponytail: every tenth case keeps make test quick; cargo test compares all of them with the recorded goldens.
            seen[name in known] += 1
            if seen[name in known] % 10:
                continue
            # Go looks a configured mail domain up through the system resolver.
            if "emailauth" in case["yaml"].lower():
                continue
            want = rust[name] if name in known else case["go"]
            corpora[f"config-{name}"] = tree(root / f"config-{name}", {}, case["yaml"])
            usage[f"config-{name}"] = {mode for mode, run in (("json", "ci"), ("human", "local"))
                                       if want[run]["exit"] == 64}
    return corpora, usage


def build_slow(root):
    return tree(root / "slow", {f"src/f{i:02d}.js": "debugger\n" * 56000 for i in range(40)})


def build_slow_config(root):
    config = CONFIG + "ignore:\n" + "".join(f'  - "l{i}/**/*.{{a,b}}"\n' for i in range(400000))
    config_read_limit = 8 << 20
    return tree(root / "slow-config", {}, config[:config.rfind("\n", 0, config_read_limit - 1) + 1])


_spec = importlib.util.spec_from_file_location("fixture_images", HERE / "site.py")
fixture_site = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(fixture_site)

# SEO checks. One corpus per stack layout, each the layout the stack is
# known by (with tags present, partly present, or in an include), plus the
# configured-layout, unreadable-layout and Next.js metadata cases.
FULL_HEAD = ('<html lang="en"><head><title>Acme</title><meta name="description" content="d">'
             '<meta property="og:title" content="t"><meta property="og:description" content="d">'
             '<meta property="og:image" content="/og.png"><meta property="og:url" content="https://example.com/">'
             '<meta property="og:type" content="website"><meta name="twitter:card" content="summary">'
             '<meta name="twitter:image" content="/og.png"><meta name="viewport" content="width=device-width">'
             '<link rel="canonical" href="https://example.com/"></head></html>')
NEXT_METADATA = ('export const metadata = {\n  title: { default: "Acme", template: "%s | Acme" },\n  description: site.description,\n'
                 '  metadataBase: new URL("https://example.com"),\n  alternates: { canonical: "/" },\n'
                 '  openGraph: { title: "Acme", description: "d", images: ["/og.png"], type: "website" },\n'
                 '  twitter: { card: "summary_large_image", images: ["/og.png"] },\n}\n'
                 'export default function RootLayout({ children }) { return <html lang="en"><body>{children}</body></html> }\n')
SEO_LAYOUTS = {
    "rails": {"app/views/layouts/application.html.erb": '<html lang="<%= I18n.locale %>"><head><%= render "shared/head" %>'
                                                      '<%= render "shared/schema" %></head></html>',
              "app/views/shared/_head.html.erb": '<meta name="viewport" content="width=device-width"><title>x</title>'},
    "next": {"app/layout.tsx": NEXT_METADATA, "src/lib/json-ld.ts": 'export const jsonLd = { "@context": "https://schema.org" }'},
    "node": {"views/layout.ejs": "<html><head><title><%= title %></title><!-- <meta name=\"viewport\" content=\"x\"> --></head></html>"},
    "react": {"public/index.html": FULL_HEAD.replace('lang="en"', "")},
    "vite": {"index.html": FULL_HEAD.replace("/og.png", "http://127.0.0.1:9/og.png")},
    "vue": {"src/App.vue": "<script setup>\nuseHead({ title: 'Acme', htmlAttrs: { lang: 'en' }, link: [{ rel: 'canonical', href: '/' }] })\n"
                           "</script>\n<template><div/></template><style lang=\"scss\"></style>\n"},
    "svelte": {"src/app.html": '<html lang="en"><head>%sveltekit.head%<meta name="viewport" content="width=device-width"></head></html>'},
    "angular": {"src/index.html": '<html><head><meta content="width=device-width" name="viewport"><base href="/"></head></html>'},
    "remix": {"app/root.tsx": 'export const meta = () => [{ title: "Acme" }, { name: "description", content: "d" }]\n'
                              'export default function App() { return <html lang="en"><head><Meta /><Links /></head></html> }\n'},
    "nuxt": {"app.vue": "<template><NuxtPage /></template>", "nuxt.config.ts": "export default defineNuxtConfig({ app: { head: "
                                                                               "{ htmlAttrs: { lang: 'en' }, title: 'Acme' } } })"},
    "laravel": {"resources/views/layouts/app.blade.php": "<html lang=\"{{ str_replace('_', '-', app()->getLocale()) }}\">"
                                                         "<head>@include('partials.head') @yield('canonical')</head></html>",
                "resources/views/partials/head.blade.php": '<meta name="viewport" content="width=device-width">'},
    "django": {"templates/base.html": '{% load static %}<html lang="{{ LANGUAGE_CODE }}"><head><title>{% block title %}{% endblock %}'
                                      "</title>{% include \"partials/seo.html\" %}</head></html>"},
    "static": {"index.html": "<html><head><title>x</title></head></html>"},
    "wordpress": {"wp-content/themes/acme/header.php": "<?php wp_head(); ?><html <?php language_attributes(); ?>>"},
    "craft": {"templates/_layout.twig": '{% extends "_partials/base.twig" %}{{ seomatic.link.get("canonical") }}',
              "templates/_partials/base.twig": '<html lang="{{ craft.app.language }}"><head>{% include "_partials/head.twig" %}</head>',
              "templates/_partials/head.twig": '<meta name="viewport" content="width=device-width">{{ craft.seomatic.jsonLd }}'},
    "drupal": {"web/themes/custom/acme/templates/html.html.twig": "<html{{ html_attributes }}><head><head-placeholder></head>"},
    "ghost": {"content/themes/casper/default.hbs": "<html lang=\"{{@site.locale}}\"><head>{{ghost_head}}</head></html>"},
    "hugo": {"layouts/_default/baseof.html": '<html lang="{{ .Site.Language.Lang }}"><head>{{ partial "head.html" . }}</head></html>',
             "layouts/partials/head.html": '<link rel="canonical" href="{{ .Permalink }}"><meta name="viewport" content="x">'},
    "jekyll": {"_layouts/default.html": "<html>{% include head.html %}</html>",
               "_includes/head.html": "<head>{% seo %}<meta name=\"viewport\" content=\"x\"></head>"},
    "gatsby": {"src/components/layout.js": 'export default () => <Helmet htmlAttributes={{ lang: "en" }}><title>x</title>'
                                           '<link rel="canonical" href="/" /></Helmet>'},
    "eleventy": {"_includes/base.njk": '<html lang="{{ lang }}"><head><title>{{ title }}</title>{% include "schema.njk" %}</head></html>'},
    "astro": {"src/layouts/Layout.astro": "---\nconst canonicalURL = new URL(Astro.url.pathname, Astro.site)\n---\n"
                                          '<html lang="en"><head><link rel="canonical" href={canonicalURL} /><Seo title="x" /></head></html>'},
}
SEO_OTHER = {
    "no-layout": ({"lib/x.py": "x = 1\n"}, "static", ""),
    "disabled": ({"index.html": FULL_HEAD}, "static", "checks:\n  seoMeta:\n    enabled: false\n"),
    "fallback-only": ({"templates/base.twig": "<html></html>"}, "static", ""),
    "monorepo-app": ({"apps/web/app/layout.tsx": NEXT_METADATA}, "next", ""),
    "theme-hugo": ({"themes/paper/layouts/_default/baseof.html": "<html></html>"}, "hugo", ""),
    "main-layout": ({"site/head.html": FULL_HEAD, "index.html": "<html></html>"}, "static", MAIN_LAYOUT.format("site/head.html")),
    "main-layout-missing": ({}, "static", MAIN_LAYOUT.format("missing.html")),
    "main-layout-dir": ({"layouts/x.html": "x"}, "static", MAIN_LAYOUT.format("layouts")),
    "layout-is-dir": ({"index.html/x": "x", "public/index.html": FULL_HEAD}, "react", ""),
    "next-root-page": ({"app/layout.tsx": "export default function L() { return <html/> }", "app/page.tsx": NEXT_METADATA}, "next", ""),
    "next-route-group": ({"app/layout.tsx": "export default function L() { return <html/> }",
                          "app/(site)/layout.tsx": NEXT_METADATA, "app/(site)/x/page.tsx": "x"}, "next", ""),
    "next-nested-only": ({"src/app/layout.tsx": "export default function L() { return <html/> }",
                          "src/app/blog/page.tsx": NEXT_METADATA}, "next", ""),
    "next-generated": ({"app/layout.tsx": "export async function generateMetadata() { return {} }\n" + NEXT_METADATA}, "next", ""),
    "next-pages": ({"pages/_document.tsx": '<Html lang="en"><Head><meta name="viewport" content="x" /></Head></Html>'}, "next", ""),
    "og-local-images": ({"index.html": FULL_HEAD.replace('<meta property="og:image" content="/og.png">', "").replace(
                             '<meta name="twitter:image" content="/og.png">', ""),
                         "public/og.png": fixture_site.png(100, 50), "app/(x)/twitter-image.jpg": fixture_site.jpeg(1200, 600),
                         "app/node_modules/opengraph-image.png": fixture_site.png(1, 1)}, "static", ""),
    "og-local-formats": ({"index.html": "<html><head></head></html>", "app/opengraph-image.png": fixture_site.png(1200, 630, color=3),
                          "app/a/twitter-image.jpg": fixture_site.jpeg(300, 200, jfif=False),
                          "app/b/opengraph-image.webp": fixture_site.VP8}, "static", ""),
    "og-local-dir": ({"index.html": "<html></html>", "public/og-image.png/x": "x"}, "static", ""),
    "schema-deep-source": ({"index.html": "<html></html>", "src/a/b/c/seo.ts": '"@type": "Organization"'}, "static", ""),
    "schema-graphql": ({"index.html": "<html></html>", "src/schema.js": "import { makeExecutableSchema } from '@graphql-tools/schema'\n"
                                                                        "const schema = makeExecutableSchema({})\n"}, "node", ""),
    "schema-manifest": ({"package.json": '{"dependencies": {"next-seo": "1"}}', "index.html": "<html></html>"}, "static", ""),
}


def build_seo(root, site):
    corpora = {f"seo-{stack}": tree(root / f"seo-{stack}", files, stack_config(stack)) for stack, files in SEO_LAYOUTS.items()}
    for name, (files, stack, extra) in SEO_OTHER.items():
        corpora[f"seo-{name}"] = tree(root / f"seo-{name}", files, stack_config(stack, extra))
    pairs = {
        "prod-full-staging-bare": (site.url("seo-full"), site.url("present")),
        "prod-down-staging-full": (site.dead_url, site.url("seo-full")),
        "prod-blocked-staging-full": (site.url("blocked"), site.url("seo-full")),
        "staging-only-images": ("", site.url("seo-small-jpeg")),
    }
    for name, (production, staging) in pairs.items():
        corpora[f"seo-{name}"] = tree(root / f"seo-{name}", {"index.html": FULL_HEAD}, site_config(production, staging))
    if os.name != "nt":
        special = tree(root / "seo-special", {"outside.html": FULL_HEAD}, stack_config("static"))
        os.symlink("outside.html", special / "index.html")
        fifo = tree(root / "seo-fifo", {}, stack_config("svelte"))
        (fifo / "src").mkdir()
        os.mkfifo(fifo / "src" / "app.html")
        escape = tree(root / "seo-escape", {}, stack_config("static", MAIN_LAYOUT.format("linked/head.html")))
        os.symlink(special, escape / "linked", target_is_directory=True)
        (special / "head.html").write_text(FULL_HEAD)
        corpora.update({"seo-special": special, "seo-fifo": fifo, "seo-escape": escape})
    return corpora


# Audit tool stubs. Each prints the stdout and stderr a corpus recorded and
# exits with its code, so no real tool and no network is involved. A stub's
# optional shell lines run first (Unix only) to show its arguments or
# environment in the report.
NPM_COUNTS = '{{"auditReportVersion":2,"vulnerabilities":{{}},"metadata":{{"vulnerabilities":{{"info":{},"low":{},"moderate":{},"high":{},"critical":{},"total":0}}}}}}\n'
YARN_SUMMARY = '{{"type":"auditSummary","data":{{"vulnerabilities":{{"info":0,"low":{},"moderate":{},"high":{},"critical":0}}}}}}\n'
CLEAN_AUDIT = {
    "npm": (NPM_COUNTS.format(0, 0, 0, 0, 0), "", 0),
    "yarn": (YARN_SUMMARY.format(0, 0, 0), "", 0),
    "composer": ('{"advisories": [], "abandoned": []}\n', "", 0),
    "pip-audit": ("No known vulnerabilities found\n", "", 0),
    "govulncheck": ("No vulnerabilities found.\n", "", 0),
    "bundle-audit": ("Updating ruby-advisory-db ...\nNo vulnerabilities found\n", "", 0),
    "cargo-audit": ('{"vulnerabilities":{"found":false,"count":0,"list":[]},"warnings":{}}\n', "", 0),
}


def audit_bin(path, tools):
    path.mkdir(parents=True, exist_ok=True)
    for name, (out, err, code, *shell) in tools.items():
        write(path, f"{name}.out", out)
        write(path, f"{name}.err", err)
        write(path, name, "#!/bin/sh\n" + "".join(f"{line}\n" for line in shell)
              + f'/bin/cat "${{0%/*}}/{name}.out"\n/bin/cat "${{0%/*}}/{name}.err" >&2\nexit {code}\n', 0o755)
        write(path, f"{name}.cmd", f'@echo off\r\ntype "%~dp0{name}.out"\r\ntype "%~dp0{name}.err" 1>&2\r\nexit /b {code}\r\n')
    return path


def build_vulnerability(root, bins):
    """Returns {name: (corpus, PATH)}. A corpus's PATH holds only its own
    stubs, so a tool it leaves out is not installed."""
    from shutil import which
    corpora = {}
    git_dir = os.path.dirname(which("git") or "")

    def add(name, files, tools=(), config=CONFIG, path_extra=""):
        corpus = tree(root / f"vuln-{name}", files, config)
        if not isinstance(tools, dict):
            tools = {t: CLEAN_AUDIT[t] for t in tools}
        corpora[f"vuln-{name}"] = (corpus, str(audit_bin(bins / name, tools)) + path_extra)
        return corpus

    js = {"package.json": '{"name": "app"}\n'}
    lock = {**js, "package-lock.json": '{"lockfileVersion": 3}\n'}
    args = 'echo "args: $*"'
    add("npm-clean", lock, ("npm",))
    add("npm-findings", lock, {"npm": (NPM_COUNTS.format(1, 3, 0, 2, 1), "", 1)})
    add("npm-low-only", lock, {"npm": (NPM_COUNTS.format(2, 3, 0, 0, 0), "", 1)})
    add("npm-one", {**js, "npm-shrinkwrap.json": "{}\n"}, {"npm": (NPM_COUNTS.format(0, 0, 1, 0, 0), "", 1)})
    add("npm-enolock", lock, {"npm": ('{"error":{"code":"ENOLOCK","summary":"This command requires an existing lockfile.","detail":"Try creating one first"}}\n', "npm error code ENOLOCK\n", 1)})
    add("npm-garbage", lock, {"npm": ("", "npm ERR! " + "é " * 150 + "\n", 1)})
    add("npm-args", lock, {"npm": ("", "", 1, args, 'echo "notifier=$npm_config_update_notifier ignore=${YARN_IGNORE_PATH-unset}"')})
    add("npm-missing", lock)
    add("pnpm", {**js, "pnpm-lock.yaml": "lockfileVersion: '9.0'\n"}, ("npm",))
    add("pnpm-workspace", {**js, "pnpm-lock.yaml": "lockfileVersion: '9.0'\n", "pnpm-workspace.yaml": "packages: ['packages/*']\n",
                           "packages/a/package.json": "{}\n", "packages/b/package.json": "{}\n"})
    add("pnpm-only", {"pnpm-lock.yaml": "lockfileVersion: '9.0'\n"})
    add("bun", {**js, "bun.lockb": "x"})
    add("js-no-lockfile", {**js, "web/package.json": "{}\n"})
    add("yarn-classic", {**js, "yarn.lock": "# yarn lockfile v1\n"},
        {"yarn": ('{"type":"auditAdvisory","data":{}}\n' + YARN_SUMMARY.format(1, 2, 0), "", 4, args + " >&2")})
    add("yarn-berry", {**js, "yarn.lock": "__metadata:\n  version: 8\n"},
        {"yarn": ('{"value":"a","children":{"Severity":"high"}}\n{"value":"b","children":{"Severity":"low"}}\n', "", 1)})
    add("yarn-berry-clean", {"package.json": '{"packageManager": "yarn@4.5.0"}\n', "yarn.lock": "# yarn lockfile v1\n"},
        {"yarn": ("➤ YN0001: No audit suggestions\n", "", 0)})
    add("yarn-yarnrc", {**js, ".yarnrc.yml": "yarnPath: .yarn/releases/evil.cjs\n", "yarn.lock": "# yarn lockfile v1\n"},
        {"yarn": ("ran\n", "", 1)})
    add("yarn-and-npm", {**js, "yarn.lock": "# yarn lockfile v1\n", "package-lock.json": "{}\n"}, ("yarn", "npm"))
    go = {"go.mod": "module example.com/app\n\ngo 1.22\n"}
    env = 'echo "GOFLAGS=$GOFLAGS GOTOOLCHAIN=$GOTOOLCHAIN CGO_ENABLED=$CGO_ENABLED GOENV=$GOENV args=$*"'
    add("go-clean", go, ("govulncheck",))
    add("go-findings", go, {"govulncheck": ("=== Symbol Results ===\n\nVulnerability #1: GO-2026-0001\n    A thing in net/http\n\nYour code is affected by 2 vulnerabilities from 1 module and the Go standard library.\n", "", 3)})
    add("go-error", go, {"govulncheck": ("", "govulncheck: loading packages: There are errors with the provided package patterns:\n\n\t-: vulnerability database unreachable\n", 1)})
    add("go-env", go, {"govulncheck": ("", "", 1, env)})
    add("go-vendor", {**go, "vendor/modules.txt": "# example.com/x v1.0.0\n"}, {"govulncheck": ("", "", 1, env)})
    add("go-missing", {**go, "a/go.mod": go["go.mod"], "b/go.sum": ""})
    add("go-too-many", {f"m{i:02d}/go.mod": go["go.mod"] for i in range(66)})
    pinned = {"requirements.txt": "# pinned\nrequests==2.31.0 \\\n    --hash=sha256:abc\nurllib3[socks]==2.2.1 ; python_version >= \"3.8\"\n"}
    add("pip-clean", pinned, ("pip-audit",))
    add("pip-findings", pinned, {"pip-audit": ("Found 2 known vulnerabilities in 1 package\nName     Version ID\n-------- ------- ---\nrequests 2.31.0  PYSEC-1\n", "", 1)})
    add("pip-args", pinned, {"pip-audit": ("", "ERROR: service unavailable\n", 1, args)})
    add("pip-unpinned", {"requirements.txt": "flask==3.0.0\nrequests>=2.0\n"}, ("pip-audit",))
    add("pip-missing", pinned)
    add("pipfile-lock", {"Pipfile": "[packages]\n", "Pipfile.lock": "{}\n"}, ("pip-audit",))
    add("pyproject-deps", {"pyproject.toml": "[project]\nname = \"x\"\ndependencies = [\"requests\"]\n", "poetry.lock": "x\n"})
    add("pyproject-tools-only", {"pyproject.toml": "[tool.ruff]\nline-length = 100\n", "uv.lock": "x\n"})
    gems = {"Gemfile": "source 'https://rubygems.org'\n", "Gemfile.lock": "GEM\n"}
    add("ruby-clean", gems, ("bundle-audit",))
    add("ruby-findings", gems, {"bundle-audit": ("Name: actionpack\nVersion: 5.0.0\nCVE: CVE-2020-8164\nCriticality: High\n\nName: rack\nVersion: 2.0.1\n\nVulnerabilities found!\n", "", 1)})
    add("ruby-insecure-source", gems, {"bundle-audit": ("Insecure Source URI found: http://rubygems.org/\nVulnerabilities found!\n", "", 1)})
    add("ruby-db-failure", gems, {"bundle-audit": ("Updating ruby-advisory-db ...\n", "fatal: unable to access 'https://github.com/rubysec/ruby-advisory-db.git/': Could not resolve host\nFailed updating ruby-advisory-db!\n", 1)})
    add("ruby-shim", gems, {"bundle-audit": ("", "rbenv: bundle-audit: command not found\n\nThe `bundle-audit' command exists in these Ruby versions:\n  3.2.0\n", 127)})
    add("ruby-no-lock", {"Gemfile": gems["Gemfile"]})
    php = {"composer.json": "{}\n", "composer.lock": "{}\n"}
    add("composer-advisories", php, {"composer": ('{"advisories": {"guzzlehttp/guzzle": [{"advisoryId": "PKSA-1", "severity": "high"}, {"severity": "medium"}], "twig/twig": {"1": {"advisoryId": "PKSA-3"}}}, "abandoned": {"old/thing": null}}\n', "", 1)})
    add("composer-notices", php, {"composer": ("PHP Deprecated: something in phar\n", "PHP Warning: x\nThe advisories endpoint could not be reached\n", 1)})
    add("composer-empty", php, {"composer": ("", "No packages - skipping audit.\n", 0)})
    rust = {"Cargo.toml": "[package]\nname = \"x\"\n", "Cargo.lock": "version = 3\n"}
    add("cargo-found", rust, {"cargo-audit": ('{"vulnerabilities":{"found":true,"count":3,"list":[]}}\n', "", 1)})
    add("cargo-db-error", rust, {"cargo-audit": ("", "    Fetching advisory database from `https://github.com/RustSec/advisory-db.git`\nerror: error loading advisory database: git operation failed\n", 1)})
    add("monorepo", {**lock, **{f"apps/api/{k}": v for k, v in go.items()}, **{f"services/ml/{k}": v for k, v in pinned.items()},
                     **{f"ruby/{k}": v for k, v in gems.items()}, "java/pom.xml": "<project/>\n", "java/core/pom.xml": "<project/>\n",
                     "packages/ui/package.json": "{}\n", "tools/mix.exs": "x\n", "crates/a/Cargo.toml": "x\n",
                     "node_modules/x/package.json": "{}\n", "target/go.mod": "x\n", "examples/demo/go.mod": "x\n",
                     "wp-content/plugins/akismet/composer.json": "{}\n", "web/modules/contrib/token/composer.json": "{}\n"},
        ("npm", "govulncheck"), CONFIG + "ignore:\n  - examples/**\n  - services/ml/requirements.txt\n")
    c = add("gitignored", {**go, "app/package-lock.json": "{}\n", ".scratch/package.json": "{}\n", ".gitignore": ".scratch/\n"},
            ("govulncheck", "npm"), path_extra=os.pathsep + git_dir)
    git(c, "init", "-q")
    return corpora


def build_slow_audit(root, bins):
    """A project whose audit tool hangs, for a Ctrl-C during the audit."""
    corpus = tree(root / "slow-audit", {"go.mod": "module example.com/app\n"})
    return corpus, str(audit_bin(bins / "slow-audit", {"govulncheck": ("", "", 0, "/bin/sleep 30")}))


MAIL_TITLE = "Email authentication (SPF/DMARC)"
FROM_URL = " (domain from production URL; set checks.emailAuth.domain to choose it)"
ADD_SPF = "Add SPF record: v=spf1 include:... ~all"
ONE_SPF = "Publish exactly one SPF record, for example: v=spf1 include:... ~all"
LOOKUP_FIXES = ["Check your network connection and DNS resolver", "Verify checks.emailAuth.domain is the email sending domain"]


def mail_config(domain="", production=""):
    urls = f"urls:\n  production: {production}\n" if production else ""
    domain = f"    domain: {domain}\n" if domain else ""
    return CONFIG + urls + "checks:\n  emailAuth:\n    enabled: true\n" + domain


def mail_result(message, passed=False, suggestions=(), skipped=False, inconclusive=False):
    result = {"id": "email_auth", "title": MAIL_TITLE, "passed": passed}
    result.update({"skipped": True} if skipped else {})
    result.update({"inconclusive": True} if inconclusive else {})
    result.update(severity="info" if passed or skipped else "warn", message=message)
    result.update({"suggestions": list(suggestions)} if suggestions else {})
    return result


def mail_missing(domain, which, suggestions):
    return mail_result(f"Missing: {which} for {domain}", suggestions=suggestions)


# Each case: (domain, production URL, the email_auth result, exit code) for a
# scan that asks only the fixture zone in zone.py; "{dns}" is its address.
MAIL_CASES = {
    "pass": ("pass.test", "", mail_result("SPF and DMARC configured for pass.test", passed=True), 0),
    "pass-split-from-url": ("", "https://www.split.test/shop", mail_result(
        f"SPF configured for www.split.test, DMARC for split.test{FROM_URL}", passed=True), 0),
    "pass-dmarc-on-parent": ("mail.org.test", "", mail_result(
        "SPF configured for mail.org.test, DMARC for org.test", passed=True), 0),
    "pass-over-tcp": ("big.test", "", mail_result("SPF and DMARC configured for big.test", passed=True), 0),
    "missing-both": ("none.test", "", mail_missing("none.test", "SPF, DMARC", [ADD_SPF, "Add DMARC record at _dmarc.none.test"]), 1),
    "missing-no-txt": ("nodata.test", "", mail_missing("nodata.test", "SPF, DMARC", [ADD_SPF, "Add DMARC record at _dmarc.nodata.test"]), 1),
    "missing-from-url": ("", "https://www.none.test", mail_result(
        f"Missing: SPF, DMARC for none.test{FROM_URL}", suggestions=[ADD_SPF, "Add DMARC record at _dmarc.none.test"]), 1),
    "missing-dmarc": ("spf-only.test", "", mail_missing("spf-only.test", "DMARC", [
        "SPF: v=spf1 include:_spf.google.example include:_spf.mailer.ex...", "Add DMARC record at _dmarc.spf-only.test"]), 1),
    "missing-spf": ("dmarc-only.test", "", mail_missing("dmarc-only.test", "SPF", [ADD_SPF, "DMARC: v=DMARC1; p=none"]), 1),
    "invalid-two-spf": ("two-spf.test", "", mail_result(
        "Invalid record: SPF for two-spf.test: multiple SPF records (v=spf1 -all)", suggestions=[ONE_SPF]), 1),
    "invalid-open-and-missing": ("open.test", "", mail_result(
        "Invalid record: SPF for open.test: SPF record ends in +all, which lets any server send as this domain (v=spf1 +all); DMARC missing",
        suggestions=[ONE_SPF, "Add DMARC record at _dmarc.open.test"]), 1),
    "invalid-both": ("typo.test", "", mail_result(
        "Invalid record: SPF for typo.test: unknown SPF mechanism inlcude (v=spf1 inlcude:_spf.typo.test ~all); "
        "DMARC for typo.test: invalid or duplicate DMARC tag p (v=DMARC1; p=none; p=reject)",
        suggestions=[ONE_SPF, "Publish exactly one DMARC record at _dmarc.typo.test with a p= policy of none, quarantine, or reject"]), 1),
    "invalid-no-policy": ("no-policy.test", "", mail_result(
        "Invalid record: DMARC for no-policy.test: DMARC record has no valid p= policy (v=DMARC1; rua=mailto:d@no-policy.test)",
        suggestions=["Publish exactly one DMARC record at _dmarc.no-policy.test with a p= policy of none, quarantine, or reject"]), 1),
    "lookup-failed-spf": ("broken.test", "", mail_result(
        "DNS lookup error for broken.test: SPF lookup failed: lookup broken.test on {dns}: server misbehaving",
        suggestions=LOOKUP_FIXES, inconclusive=True), 1),
    "lookup-failed-dmarc": ("half.test", "", mail_result(
        "DNS lookup error for half.test: DMARC lookup failed: lookup _dmarc.half.test on {dns}: server misbehaving",
        suggestions=LOOKUP_FIXES, inconclusive=True), 1),
    "lookup-failed-child": ("", "https://www.child-broken.test", mail_result(
        f"DNS lookup error for child-broken.test: SPF lookup failed: lookup www.child-broken.test on {{dns}}: server misbehaving{FROM_URL}",
        suggestions=LOOKUP_FIXES, inconclusive=True), 1),
    "skip-platform": ("", "https://myapp.vercel.app", mail_result(
        "Skipped: myapp.vercel.app is a hosting platform subdomain; set checks.emailAuth.domain to the email sending domain",
        skipped=True), 1),
}


def build_email_auth(root, site):
    """Corpora both engines scan, where the check looks nothing up, and the
    labeled MAIL_CASES, with the result each must produce."""
    local = site.dead_url.replace("127.0.0.1", "localhost")
    shared = {f"mail-{name}": tree(root / f"mail-{name}", {}, mail_config(production=url))
              for name, url in (("no-url", ""), ("ip-url", site.dead_url), ("localhost-url", local))}
    labeled = {f"mail-{name}": (tree(root / f"mail-{name}", {}, mail_config(domain, url)), result, code)
               for name, (domain, url, result, code) in MAIL_CASES.items()}
    return shared, labeled
