"""Compare `launchkit __engine <command>` with the engine's own command.

Each case writes the same files into two fresh project directories, runs
`launchkit-engine <args>` in one and `launchkit __engine <args>` in the
other with the same standard input, and compares the exit code, stdout,
stderr (with each directory's path written as <project>) and every file
left in the directory, byte for byte. HOME points at an empty directory
per run, so nothing reads or writes the real one.

Where the two differ on purpose, known_differences.json gives the
reason and the Rust tests it lists pin the behavior. init is also
answered through a terminal by init_pty.py.

    python3 tests/parity/commands.py
"""
import os
import re
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
import golden  # noqa: E402
BIN = REPO / "target" / "release"
EXE = ".exe" if os.name == "nt" else ""
ENGINES = {"go": [str(BIN / f"launchkit-engine{EXE}")], "rust": [str(BIN / f"launchkit{EXE}"), "__engine"]}
LIMIT_S = 30

COMMENTED = """# Config for Example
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
"""
LAYOUT = "projectName: example\r\n\r\n# skipped on purpose\r\nignore:\r\n    - sitemap\r\n    - seoMeta\r\n\r\nservices:\r\n    stripe: { declared: true }\r\n"
SIMPLE = "projectName: demo\n"


def case(args, files=None, stdin="", random_key=False):
    return {"args": args, "files": {"preflight.yml": SIMPLE} if files is None else files, "stdin": stdin,
            "random_key": random_key}


def cfg(text):
    return {"preflight.yml": text}

# A 32-hex IndexNow key built at run time, never stored as a literal.
KEY = "".join("0123456789abcdef"[(i * 7) % 16] for i in range(32))
# Every service answered in catalog order: yes for the even ones.
FULL_LIST = "".join("y\n" if i % 2 == 0 else "n\n" for i in range(73))
ANSWERS = "My Site\nstaging.example.com\nlocalhost:3000\n"
PACKAGE_SERVICES = ('{"name": "mixpanel-exporter", "description": "take payments with stripe",'
                    ' "dependencies": {"stripe" : "^14", "@sentry/node": "^8"},'
                    ' "devDependencies": {"resend": "^3"}, "scripts": {"firebase": "echo"}}')


def init(args=("--yes",), files=None, stdin="", random_key=False):
    return case(["init", *args], {} if files is None else files, stdin, random_key)


INIT_CASES = {
    "init-help": init(["--help"]),
    "init-short-help": init(["-h"]),
    "init-extra-arg": init(["x"]),
    "init-bad-flag": init(["--bogus"]),
    "init-yes-bad-bool": init(["--yes=maybe"]),
    "init-yes-empty": init(),
    "init-yes-static": init(files={"index.html": "<html></html>\n"}),
    "init-input-ended": init([], {"index.html": "<html></html>\n"}),
    "init-input-ends-midway": init([], {}, "name\n\n"),
    "init-answers": init([], {"index.html": "<html></html>\n"}, ANSWERS + "1\ny\nn\nn\nyes\n"),
    "init-answers-no-newline": init([], {}, ANSWERS + "\n\n\n\n\nn"),
    "init-full-list": init([], {}, "\n\n\n2\n" + FULL_LIST + "y\nn\ny\nbad domain\nMail.Example.COM.\nyes\n1\npasted-key\nn\n"),
    "init-email-domain-then-eof": init([], {}, "\n\n\n\nn\nn\ny\nhttp://x\n"),
    "init-email-domain-empty": init([], {}, "\n\n\n\nn\nn\ny\n\nn\nn\n"),
    "init-existing-kept": init(files={"preflight.yml": SIMPLE}),
    "init-existing-overwritten": init([], {"preflight.yml": SIMPLE}, "y\n" + ANSWERS + "\n\n\n\n\n\n"),
    "init-existing-force": init(["--force", "--yes"], {"preflight.yml": SIMPLE}),
    "init-services": init(files={"package.json": PACKAGE_SERVICES, ".env": "\ufeffexport POSTHOG_KEY=x\n# SLACK_TOKEN=x\n",
                                 "apps/web/.env.local": "TWILIO_SID=1\n", "Gemfile": "# gem 'rollbar'\ngem \"bugsnag\" # errors\n",
                                 "composer.json": '{"description": "mailgun", "require": {"algolia/algoliasearch-client-php": "^4"}}'}),
    "init-services-confirmed": init([], {"package.json": PACKAGE_SERVICES}, "\n\n\nn\ny\nn\n1\n\n\n\n\n\n"),
    "init-bad-package-json": init(files={"package.json": '{"dependencies": {"stripe": "^1",}}'}),
    "init-source-patterns": init(files={"index.html": '<script>load("https://cdn.usefathom.com/script.js")</script>\n',
                                        "src/app.py": "from openai import OpenAI\n", "node_modules/x/a.js": "posthog.init(1)\n",
                                        "public/a.js": "Sentry.init()\n", "lib/public/b.js": "Rollbar.init()\n"}),
    "init-local-script": init(files={"index.html": '<script async src="http://127.0.0.1:1/x.js"></script>\n<script src="/local.js"></script>\n'}),
    "init-monorepo-next": init(files={"apps/web/next.config.js": "module.exports = {}\n", "apps/web/app/layout.tsx": "export default 1\n",
                                      "apps/web/package.json": '{"dependencies": {"next": "15.0.0", "@clerk/nextjs": "^5"}}'}),
    "init-rails": init(files={"Gemfile": "gem 'rails'\n", "config/routes.rb": "", "Gemfile.lock": "GEM\n  specs:\n    rails (7.1.3)\n",
                              "app/views/layouts/application.html.erb": "<head></head>\n"}),
    "init-wordpress": init(files={"wp-config.php": "<?php\n", "wp-includes/version.php": "<?php\n$wp_version = '6.5.2';\n",
                                  "wp-content/themes/zeta/header.php": "", "wp-content/themes/alpha/header.php": "",
                                  "wp-content/plugins/x/mail.php": "postmarkapp.com\n"}),
    "init-laravel": init(files={"artisan": "", "composer.json": '{"require": {"laravel/framework": "^11.9"}}',
                                "resources/views/layouts/app.blade.php": ""}),
    "init-next-lock": init(files={"package.json": '{"dependencies": {"next": "^15.1.0"}}',
                                  "package-lock.json": '{"packages": {"node_modules/next": {"version": "15.1.3"}}}'}),
    "init-static-build-tools": init(files={"package.json": '{"devDependencies": {"tailwindcss": "^3"}}', "index.html": ""}),
    "init-node-app": init(files={"package.json": '{"scripts": {"start": "node server.js"}}'}),
    "init-python-vite": init(files={"package.json": '{"devDependencies": {"vite": "^5"}}', "requirements.txt": "flask\n"}),
    "init-django": init(files={"requirements.txt": "django\n", "manage.py": "", "templates/base.html": ""}),
    "init-go": init(files={"go.mod": "module x\n"}),
    "init-hugo-theme": init(files={"hugo.toml": "", "themes/b/layouts/_default/baseof.html": "", "themes/a/layouts/x.html": ""}),
    "init-indexnow-env": init(files={".env": f"INDEXNOW_KEY='{KEY}'\n"}),
    "init-indexnow-key-file": init(files={f"public/{KEY}.txt": KEY + "\n"}),
    "init-indexnow-dynamic": init(files={"bin/deploy": f'INDEXNOW_KEY="{KEY}"\ncurl "https://api.indexnow.org/indexnow?key=$INDEXNOW_KEY"\n'}),
    "init-indexnow-mailchimp-key": init(files={"lib/indexnow.rb": f'class IndexNow\n  key = "{KEY}-us6"\nend\n'}, random_key=True),
    "init-indexnow-generated": init(files={"package.json": '{"dependencies": {"indexnow": "^1"}}', "public/.keep": ""}, random_key=True),
    "init-indexnow-eleventy": init(files={".eleventy.js": "", "src/index.njk": "", ".env": "INDEXNOW_KEY=\n"}, random_key=True),
    "init-indexnow-pasted": init([], {".env.example": "INDEXNOW_KEY=your_key_here\n"}, "\n\n\ny\n1\n\n\n\n\n1\nmy key\n\n"),
    "init-gitignore-covered": init(files={".gitignore": "node_modules\n/preflight.yml\n"}),
    "init-gitignore-negated": init(files={".gitignore": "*.yml\n!preflight.yml\n"}),
    "init-gitignore-no-newline": init(files={".gitignore": "node_modules"}),
    "init-gitignore-class": init(files={".gitignore": "preflight.[x-z]ml\n"}),
    "init-gitignore-bad-glob": init(files={".gitignore": "preflight.yml[\n# preflight.yml\n"}),
    "init-gitignore-declined": init([], {".gitignore": "x\n"}, "\n\n\n\n\n\n\n\nn\n"),
    **{f"init-name-{i}": init([], {}, f"{name}\n\n\n\n\n\n\n\n\n") for i, name in enumerate(
        ["yes", "a: b #c", "it's", "123", "-dash", "x" * 150 + " y", "~", "[x]", "été"])},
}


CASES = {
    "checks": case(["checks"]),
    "checks-help": case(["checks", "--help"]),
    "checks-short-help": case(["checks", "-h"]),
    "checks-extra-arg": case(["checks", "x"]),
    "checks-bad-flag": case(["checks", "--bogus"]),
    "checks-bad-shorthand": case(["checks", "-hx"]),
    "checks-help-false": case(["checks", "--help=false"]),
    "checks-help-bad-bool": case(["checks", "--help=maybe"]),
    "checks-bad-syntax": case(["checks", "---x"]),
    "checks-dashdash-arg": case(["checks", "--", "x"]),
    **{f"completion-{shell}": case(["completion", shell]) for shell in ("bash", "zsh", "fish", "powershell")},
    **{f"completion-{shell}-no-desc": case(["completion", shell, "--no-descriptions"]) for shell in ("bash", "zsh", "fish", "powershell")},
    **{f"completion-{shell}-help": case(["completion", shell, "--help"]) for shell in ("bash", "zsh", "fish", "powershell")},
    "completion": case(["completion"]),
    "completion-help": case(["completion", "--help"]),
    "completion-unknown-shell": case(["completion", "tcsh"]),
    "completion-bad-flag": case(["completion", "--bogus"]),
    "completion-extra-arg": case(["completion", "bash", "x"]),
    "completion-flag-before-shell": case(["completion", "-h", "bash"]),
    "completion-no-desc-false": case(["completion", "zsh", "--no-descriptions=0"]),
    "completion-no-desc-bad": case(["completion", "zsh", "--no-descriptions=x"]),
    "ignore-help": case(["ignore", "--help"]),
    "ignore-no-args": case(["ignore"]),
    "ignore-three-args": case(["ignore", "a", "b", "c"]),
    "ignore-no-config": case(["ignore", "sitemap"], {}),
    "ignore-add-commented": case(["ignore", "sitemap"], cfg(COMMENTED)),
    "ignore-append-commented": case(["ignore", "llms_txt"], cfg(COMMENTED + "ignore:\n  - sitemap\n")),
    "ignore-already": case(["ignore", "sitemap"], cfg(COMMENTED + "ignore:\n  - sitemap\n")),
    "ignore-already-spelled": case(["ignore", "index_now"], cfg(SIMPLE + "ignore:\n  - indexnow\n")),
    "ignore-crlf-append": case(["ignore", "llms_txt"], cfg(LAYOUT)),
    "ignore-crlf-rename": case(["ignore", "seo_meta"], cfg(LAYOUT)),
    "ignore-flow-append": case(["ignore", "robots_txt"], cfg("projectName: example\nignore: [sitemap, 'llms_txt']\n")),
    "ignore-flow-empty": case(["ignore", "robots_txt"], cfg("projectName: example\nignore: []\n")),
    "ignore-glob": case(["ignore", "web/tools/**/*.php"], cfg(COMMENTED)),
    "ignore-glob-quoted-simple": case(["ignore", "*.min.js"], cfg(SIMPLE + "ignore:\n  - sitemap\n")),
    "ignore-dot-glob": case(["ignore", ".cache/**"], cfg(SIMPLE + "ignore:\n  - sitemap\n")),
    "ignore-number-glob": case(["ignore", "1.5"], cfg(SIMPLE + "ignore:\n  - sitemap\n")),
    "ignore-unknown": case(["ignore", "sitemapp"], cfg(COMMENTED)),
    "ignore-renamed-arg": case(["ignore", "robotsTxt"], cfg(SIMPLE)),
    "ignore-renamed-entry": case(["ignore", "seo_meta"], cfg("projectName: demo\nignore:\n  - seoMeta\n  - llmsTxt\n")),
    "ignore-dedupe": case(["ignore", "index_now"], cfg("projectName: demo\nignore:\n  - indexNow\n  - sitemap\n  - indexnow\n  - index_now\n")),
    "ignore-service-id": case(["ignore", "indexnow"], cfg("projectName: demo\nignore:\n  - indexNow\n")),
    "ignore-multi-doc": case(["ignore", "sitemap"], cfg("projectName: one\n---\nprojectName: two\n")),
    "ignore-leading-marker": case(["ignore", "sitemap"], cfg("---\nprojectName: one\n")),
    "ignore-comment-only": case(["ignore", "sitemap"], cfg("# nothing configured yet\n")),
    "ignore-empty-file": case(["ignore", "sitemap"], cfg("")),
    "ignore-marker-only": case(["ignore", "sitemap"], cfg("---\n")),
    "ignore-scalar-root": case(["ignore", "sitemap"], cfg("~\n")),
    "ignore-list-root": case(["ignore", "sitemap"], cfg("- a\n")),
    "ignore-null-list": case(["ignore", "llms_txt"], cfg("a: 1\nignore: ~\nb: 2\n")),
    "ignore-bare-key": case(["ignore", "llms_txt"], cfg("ignore:\n")),
    "ignore-scalar-list": case(["ignore", "llms_txt"], cfg("a: 1\nignore: sitemap\nb: 2\n")),
    "ignore-flow-root": case(["ignore", "llms_txt"], cfg("{a: 1}\n")),
    "ignore-no-newline": case(["ignore", "llms_txt"], cfg("projectName: demo")),
    "ignore-no-newline-list": case(["ignore", "llms_txt"], cfg("projectName: demo\nignore:\n  - sitemap")),
    "ignore-per-path-not-secrets": case(["ignore", "sitemap", "x.js"], cfg(SIMPLE)),
    "ignore-secrets-path": case(["ignore", "secrets", "web/js/golden-hour.js"], cfg(SIMPLE)),
    "ignore-secrets-path-again": case(["ignore", "secrets", "a.js"], cfg(SIMPLE + "checks:\n  secrets:\n    enabled: true\n    allowlist:\n      - path: a.js\n")),
    "ignore-secrets-path-append": case(["ignore", "secrets", "b.js"], cfg(SIMPLE + "checks:\n  secrets:\n    enabled: true\n    allowlist:\n      - path: a.js\n")),
    "ignore-secrets-path-with-fingerprint": case(["ignore", "secrets", "b.js"], cfg(SIMPLE + "checks:\n  secrets:\n    enabled: true\n    allowlist:\n      - path: a.js\n        fingerprint: abc\n")),
    "ignore-secrets-path-existing-checks": case(["ignore", "secrets", "b.js"], cfg(SIMPLE + "checks:\n  healthEndpoint:\n    enabled: true\n")),
    "ignore-secrets-path-disabled": case(["ignore", "secrets", "b.js"], cfg(SIMPLE + "checks:\n  secrets:\n    enabled: false\n")),
    "ignore-secrets-path-empty-block": case(["ignore", "secrets", "b.js"], cfg(SIMPLE + "checks:\n  secrets:\n    allowlist: []\n")),
    "ignore-secrets-path-quoted": case(["ignore", "secrets", "*.pem"], cfg(SIMPLE)),
    "unignore-help": case(["unignore", "-h"]),
    "unignore-no-args": case(["unignore"]),
    "unignore-two-args": case(["unignore", "a", "b"]),
    "unignore-no-config": case(["unignore", "sitemap"], {}),
    "unignore-missing": case(["unignore", "sitemap"], cfg(SIMPLE)),
    "unignore-not-listed": case(["unignore", "llms_txt"], cfg(SIMPLE + "ignore:\n  - sitemap\n")),
    "unignore-one": case(["unignore", "sitemap"], cfg(COMMENTED + "ignore:\n  - sitemap\n  - llms_txt\n")),
    "unignore-last": case(["unignore", "llms_txt"], cfg(COMMENTED + "ignore:\n  - llms_txt\n")),
    "unignore-crlf": case(["unignore", "sitemap"], cfg(LAYOUT)),
    "unignore-old-spelling": case(["unignore", "llms_txt"], cfg("projectName: demo\nignore:\n  - seo_meta\n  - llmsTxt\n")),
    "unignore-flow": case(["unignore", "llms_txt"], cfg("projectName: example\nignore: [sitemap, 'llms_txt', robots_txt]\n")),
    "unignore-flow-last": case(["unignore", "sitemap"], cfg("projectName: example\nignore: [sitemap]\n")),
    "unignore-multi-doc": case(["unignore", "sitemap"], cfg("projectName: one\n---\nprojectName: two\n")),
    "unignore-scalar-list": case(["unignore", "sitemap"], cfg("ignore: sitemap\n")),
    "ignore-quoted-entry": case(["ignore", "llms_txt"], cfg("ignore:\n  - 'sitemap'\n")),
    "unignore-quoted-entry": case(["unignore", "sitemap"], cfg("ignore:\n  - \"sitemap\"\n  - llms_txt\n")),
    "unignore-entry-comment": case(["unignore", "sitemap"], cfg(SIMPLE + "ignore:\n  - sitemap # why\n  - llms_txt\n")),
    "ignore-alias-entry": case(["ignore", "llms_txt"], cfg("x: &a sitemap\nignore:\n  - *a\n")),
    "ignore-trailing-comment": case(["ignore", "llms_txt"], cfg("a: 1\n# end\n")),
    "ignore-list-in-middle": case(["ignore", "llms_txt"], cfg("ignore:\n  - sitemap\nb: 2\n")),
    "ignore-list-unindented": case(["ignore", "llms_txt"], cfg("ignore:\n- sitemap\nb: 2\n")),
    "ignore-bom": case(["ignore", "llms_txt"], {"preflight.yml": b"\xef\xbb\xbfa: 1\n"}),
    "ignore-secrets-flow-allowlist": case(["ignore", "secrets", "x.js"], cfg("checks:\n  secrets:\n    allowlist: [{path: a.js}]\n")),
    "ignore-secrets-null-checks": case(["ignore", "secrets", "x.js"], cfg("a: 1\nchecks:\nb: 2\n")),
    "ignore-secrets-null-secrets": case(["ignore", "secrets", "x.js"], cfg("checks:\n  secrets:\n  b: {}\n")),
    "ignore-secrets-flow-checks": case(["ignore", "secrets", "x.js"], cfg("checks: {secrets: {enabled: true}}\n")),
    "ignore-secrets-path-comment-sign": case(["ignore", "secrets", "my file #1.js"], cfg("a: 1\n")),
    "ignore-secrets-path-colon": case(["ignore", "secrets", "a: b"], cfg("a: 1\n")),
    "ignore-secrets-path-empty": case(["ignore", "secrets", ""], cfg("a: 1\n")),
    "ignore-secrets-path-unicode": case(["ignore", "secrets", "\u00e9.js"], cfg("a: \u00e9\n")),
    "ignore-secrets-multibyte-before": case(["ignore", "secrets", "x.js"], cfg("checks:\n  healthEndpoint:\n    path: /caf\u00e9\n")),
    "ignore-replaces-multibyte-scalar": case(["ignore", "sitemap"], cfg("projectName: demo\nignore: caf\u00e9\n")),
    "ignore-secrets-path-brackets": case(["ignore", "secrets", "app/posts/[slug]/page.tsx"], cfg("a: 1\n")),
    "ignore-glob-class": case(["ignore", "src/[a-z]/*.js"], cfg("a: 1\n")),
    "ignore-glob-braces": case(["ignore", "src/{a,b}.js"], cfg("a: 1\n")),
    "ignore-glob-braces-append": case(["ignore", "src/{a,b}.js"], cfg("ignore:\n  - sitemap\n")),
    "ignore-secrets-path-underscore": case(["ignore", "secrets", "_"], cfg("a: 1\n")),
    "ignore-secrets-append-no-enabled": case(["ignore", "secrets", "b.js"], cfg("checks:\n  secrets:\n    allowlist:\n      - path: a.js\n")),
    "ignore-secrets-null-allowlist": case(["ignore", "secrets", "b.js"], cfg("checks:\n  secrets:\n    allowlist: ~\n")),
    "ignore-secrets-empty-flow-secrets": case(["ignore", "secrets", "b.js"], cfg("checks:\n  secrets: {}\n")),
    "ignore-secrets-flow-secrets": case(["ignore", "secrets", "b.js"], cfg("checks:\n  secrets: {a: 1}\n")),
    "unignore-only-key": case(["unignore", "sitemap"], cfg("ignore:\n  - sitemap\n")),
    "unignore-only-key-flow": case(["unignore", "sitemap"], cfg("ignore: [sitemap]\n")),
    "unignore-flow-trailing-run": case(["unignore", "index_now"], cfg("ignore: [sitemap, indexnow, index_now]\n")),
    "ignore-flow-trailing-duplicates": case(["ignore", "index_now"], cfg("ignore: [sitemap, indexNow, indexnow, index_now]\n")),
    **INIT_CASES,
}


def snapshot(root):
    return {str(p.relative_to(root)): p.read_bytes() for p in sorted(root.rglob("*")) if p.is_file() and ".home" not in p.parts}


def run_one(engine, spec, root):
    project = root / engine / "site"
    project.mkdir(parents=True)
    home = project / ".home"
    home.mkdir()
    for rel, body in spec["files"].items():
        path = project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body.encode() if isinstance(body, str) else body)
    env = {**os.environ, "HOME": str(home), "USERPROFILE": str(home), "NO_COLOR": "1", "PREFLIGHT_NO_UPDATE_CHECK": "1"}
    proc = subprocess.run([*ENGINES[engine], *spec["args"]], cwd=project, input=spec["stdin"].encode(),
                          capture_output=True, env=env, timeout=LIMIT_S)
    def norm(b):
        b = b.replace(str(project).encode(), b"<project>")
        return re.sub(rb"[0-9a-f]{32}", b"<key>", b) if spec["random_key"] else b
    files = {norm(k.encode()).decode(): norm(v) for k, v in snapshot(project).items()}
    return proc.returncode, norm(proc.stdout), norm(proc.stderr), files


def reference(key, rust, live, fields=("exit", "stdout", "stderr", "files")):
    """The reference result for a case: live() in live mode, else the
    recorded one (recording it first in record mode); None when none is recorded."""
    if golden.MODE == "live":
        return live()
    if golden.MODE == "record":
        golden.put("commands", key, golden.encode(dict(zip(fields, rust))))
    rec = golden.get("commands", key)
    return rec and tuple(golden.decode(rec)[f] for f in fields)


def compare(name, spec):
    with TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        rust = run_one("rust", spec, root)
        go = reference(name, rust, lambda: run_one("go", spec, root))
    shown = "go" if golden.MODE == "live" else "recorded"
    same = go == rust
    if go is None:
        print(f"   {name}: no recorded output")
    elif not same:
        print(f"   {name}: {shown} exit {go[0]}, rust exit {rust[0]}")
        for label, g, r in (("stdout", go[1], rust[1]), ("stderr", go[2], rust[2])):
            if g != r:
                print(f"     {label} {shown}: {g[:400]!r}\n     {label} rust: {r[:400]!r}")
        for path in sorted(set(go[3]) | set(rust[3])):
            if go[3].get(path) != rust[3].get(path):
                print(f"     {path} {shown}: {go[3].get(path, b'(missing)')[:400]!r}\n     {path} rust: {rust[3].get(path, b'(missing)')[:400]!r}")
    print(f"{'cmd-' + name:40} {'identical' if same else 'DIFF'}", flush=True)
    return same


def refuse_public_scripts():
    """init fetches every http(s) script a page names, so a case may only
    name scripts on 127.0.0.1."""
    script = re.compile(r"""<script[^>]*\bsrc\s*=\s*["']?(https?://[^"'\s>]*)""", re.IGNORECASE)
    public = sorted({(name, url) for name, spec in CASES.items() for body in spec["files"].values()
                     for url in script.findall(body if isinstance(body, str) else body.decode(errors="replace"))
                     if urlsplit(url).hostname != "127.0.0.1"})
    if public:
        raise SystemExit(f"cases name scripts on public hosts: {public}")


def run_all():
    import init_pty
    refuse_public_scripts()
    return [compare(name, spec) for name, spec in CASES.items()] + init_pty.run_all()


if __name__ == "__main__":
    results = run_all()
    print(f"identical: {sum(results)}/{len(results)}")
    sys.exit(0 if all(results) else 1)
