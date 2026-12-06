import importlib.util
import json
import os
from pathlib import Path
import subprocess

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
    write(root, "preflight.yml", config)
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
    write(g / "apps" / "web", "preflight.yml", CONFIG)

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
    return corpora


ENV_ON = CONFIG + "checks:\n  envParity:\n    enabled: true\n"
PEM = ('APP_KEY=base64:abc=\nJWT_PRIVATE_KEY="-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7\n'
       'FAKElastlineOFtheKEYmaterial0123456789==\n-----END PRIVATE KEY-----"\nSINGLE=\'line one\nOTHER_LOOKING=value\n'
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
    "drive-part": ({"config/.env": "A=1\n", ".env.example": "A=\n"}, "config/C:x/.env", ".env.example"),
    "device-part": ({"config/.env": "A=1\n", ".env.example": "A=\n"}, "config/NUL/.env", ".env.example"),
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


def build_parity(root):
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
    return {"self-launchkit": path}


def build_config(root):
    known = {c for e in json.loads((HERE / "known_differences.json").read_text()) for c in e.get("cases", [])}
    corpora, usage, seen = {}, {}, 0
    for suite in sorted((HERE / "config").glob("*.json")):
        if suite.name.endswith(".rust.json"):
            continue
        for name, case in json.loads(suite.read_text()).items():
            go_fetches_urls = "urls" in case.get("yaml", "").lower()
            if name in known or "yaml" not in case or go_fetches_urls:
                continue
            # ponytail: every tenth case keeps make test quick; cargo test compares all of them with Go's goldens.
            seen += 1
            if seen % 10:
                continue
            corpora[f"config-{name}"] = tree(root / f"config-{name}", {}, case["yaml"])
            usage[f"config-{name}"] = {mode for mode, run in (("json", "ci"), ("human", "local"))
                                       if case["go"][run]["exit"] == 64}
    return corpora, usage


def build_slow(root):
    return tree(root / "slow", {f"src/f{i:02d}.js": "debugger\n" * 56000 for i in range(40)})


def build_slow_config(root):
    config = CONFIG + "ignore:\n" + "".join(f'  - "l{i}/**/*.{{a,b}}"\n' for i in range(400000))
    config_read_limit = 8 << 20
    return tree(root / "slow-config", {}, config[:config.rfind("\n", 0, config_read_limit - 1) + 1])
