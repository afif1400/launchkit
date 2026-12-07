"""Write src/engine/catalog_services.rs from the service catalog source.

    python3 tests/parity/gen_services.py          # rewrite the file
    python3 tests/parity/gen_services.py --check  # exit 1 when it is stale

Reads engine/internal/catalog/catalog.go and engine/internal/checks/*.go as
text: the catalog's service order, each service's check (its table entry or
the shape its own check follows), the source and dependency signals, and the
usual env names of each prefix. Fails loudly on any shape it does not know.
"""
import json
from pathlib import Path
import re
import sys

REPO = Path(__file__).resolve().parents[2]
CATALOG = REPO / "engine/internal/catalog/catalog.go"
CHECKS = REPO / "engine/internal/checks"
OUT = REPO / "src/engine/catalog_services.rs"

TOKEN = re.compile(r'''
    (?P<space>\s+)
  | (?P<comment>//[^\n]*|/\*.*?\*/)
  | (?P<raw>`[^`]*`)
  | (?P<str>"(?:[^"\\\n]|\\.)*")
  | (?P<rune>'(?:[^'\\\n]|\\.)*')
  | (?P<ident>[A-Za-z_][A-Za-z0-9_]*)
  | (?P<punct>[{}()\[\],:.=*+&!<>;-]|[^\s])
''', re.S | re.X)


GO_ESCAPE = re.compile(r'\\(?:x([0-9a-fA-F]{2})|u([0-9a-fA-F]{4})|U([0-9a-fA-F]{8})|([0-7]{3})|(.))')
SIMPLE = {"a": "\a", "b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t", "v": "\v", "\\": "\\", "'": "'", '"': '"'}


def go_escape(m):
    x, u, big, octal, simple = m.groups()
    if simple is not None:
        return SIMPLE[simple]
    if x or octal:
        return "\0"  # a byte escape; rs() refuses to emit it
    return chr(int(u or big, 16))


def tokens(src):
    out = []
    for m in TOKEN.finditer(src):
        kind = m.lastgroup
        if kind in ("space", "comment"):
            continue
        text = m.group()
        if kind == "raw":
            out.append(("str", text[1:-1]))
        elif kind == "str":
            out.append(("str", GO_ESCAPE.sub(go_escape, text[1:-1])))
        else:
            out.append((kind, text))
    return out


class Parser:
    def __init__(self, toks, i=0):
        self.t, self.i = toks, i

    def peek(self, n=0):
        return self.t[self.i + n] if self.i + n < len(self.t) else ("eof", "")

    def take(self, text=None):
        tok = self.peek()
        if text is not None and tok[1] != text:
            raise SystemExit(f"gen_services: expected {text!r}, found {tok[1]!r} near token {self.i}")
        self.i += 1
        return tok

    def value(self):
        """A string, a string list, regexp.MustCompile(s), re(s, ...), a
        composite literal or an identifier."""
        kind, text = self.peek()
        if kind == "str":
            self.take()
            return text
        if text == "[":
            self.take("[")
            self.take("]")
            while self.peek()[1] != "{":
                self.take()
            return self.items("{", "}")
        if text == "regexp" and self.peek(2)[1] == "MustCompile":
            self.take(), self.take("."), self.take("MustCompile"), self.take("(")
            s = self.take()[1]
            self.take(")")
            return s
        if text == "re" and self.peek(1)[1] == "(":
            self.take()
            return self.items("(", ")")
        if kind == "ident" and self.peek(1)[1] == "{":
            self.take()
            return self.value()
        if text == "{":
            return self.fields() if self.peek(2)[1] == ":" else self.items("{", "}")
        if kind == "ident":
            self.take()
            return ("ident", text)
        raise SystemExit(f"gen_services: unexpected {text!r}")

    def items(self, open_, close):
        self.take(open_)
        out = []
        while self.peek()[1] != close:
            out.append(self.value())
            if self.peek()[1] == ",":
                self.take()
        self.take(close)
        return out

    def fields(self):
        self.take("{")
        out = {}
        while self.peek()[1] != "}":
            key = self.take()[1]
            if key == "," or self.peek()[1] != ":":
                continue
            self.take(":")
            out[key] = self.value()
            if self.peek()[1] == ",":
                self.take()
        self.take("}")
        return out


def go_sources():
    return {p.name: p.read_text() for p in sorted(CHECKS.glob("*.go")) if not p.name.endswith("_test.go")}


def find(src, pattern, what):
    m = re.search(pattern, src, re.S)
    if not m:
        raise SystemExit(f"gen_services: {what} not found")
    return m


def literal_after(src, pattern, what):
    """The Go value that follows the first match of pattern."""
    m = find(src, pattern, what)
    toks = tokens(src[m.end():])
    return Parser(toks).value()


def func_body(src, header):
    start = find(src, re.escape(header) + r"[^{]*\{", header).end()
    depth = 1
    for tok in TOKEN.finditer(src, start):
        if tok.lastgroup in ("comment", "raw", "str"):
            continue
        if tok.group() == "{":
            depth += 1
        elif tok.group() == "}":
            depth -= 1
            if depth == 0:
                return src[start:tok.start()]
    raise SystemExit(f"gen_services: unterminated {header}")


def call_args(body, func):
    """The string arguments of each call to func in body, in order, after
    the receiver arguments (c.ID(), c.Title())."""
    out = []
    for m in re.finditer(re.escape(func) + r"\(c\.ID\(\), c\.Title\(\),", body):
        args = Parser(tokens("(" + body[m.end():])).items("(", ")")
        if not all(isinstance(a, str) for a in args):
            raise SystemExit(f"gen_services: {func} takes a non-literal argument: {args}")
        out.append(args)
    return out


def catalog_ids():
    src = CATALOG.read_text()
    block = find(src, r"var Services = \[\]Service\{(.*?)\n\}\n", "catalog.Services").group(1)
    return re.findall(r'\{ID: "(\w+)"', block)


def service_check_map(srcs):
    body = find(srcs["services.go"], r"var ServiceChecks = map\[string\]Check\{(.*?)\n\}\n", "ServiceChecks").group(1)
    return dict(re.findall(r'"(\w+)":\s*(\w+)', body))


def go_map(src, name):
    return literal_after(src, r"var " + name + r" = map\[string\][^{]*", name)


def go_title(srcs, typ):
    for src in srcs.values():
        m = re.search(r"func \(c " + typ + r"\) Title\(\) string\s*\{\s*return \"([^\"]*)\"", src)
        if m:
            return m.group(1)
    raise SystemExit(f"gen_services: no Title for {typ}")


def run_body(srcs, typ):
    for src in srcs.values():
        header = f"func (c {typ}) Run(ctx Context)"
        if header in src:
            return func_body(src, header)
    raise SystemExit(f"gen_services: no Run for {typ}")


def name_templates(body, n):
    """The literal suffixes added to c.name, in order."""
    found = re.findall(r'c\.name\s*\+\s*"([^"]*)"', body)
    if len(found) != n:
        raise SystemExit(f"gen_services: expected {n} c.name messages, found {found}")
    return found


def entries():
    srcs = go_sources()
    all_src = "\n".join(srcs.values())
    checks = service_check_map(srcs)
    signals = go_map(srcs["service_signals.go"], "serviceSignals")
    bespoke_code = go_map(srcs["service_signals.go"], "bespokeCodePatterns")
    env_names = go_map(srcs["env_values.go"], "serviceEnvNames")
    tables = {}
    for m in re.finditer(r"var (\w+) = ServiceCheck\{", all_src):
        tables[m.group(1)] = Parser(tokens(all_src[m.end() - 1:])).fields()

    email_run = func_body(srcs["email_services.go"], "func (c transactionalEmailCheck) run(ctx Context)")
    email_found, _env_reference, email_missing = name_templates(email_run, 3)
    consent_run = func_body(srcs["cookie_consent_services.go"], "func (c consentPlatformCheck) run(ctx Context)")
    consent_live, consent_code_live, consent_ensure_end, consent_code, consent_missing = name_templates(consent_run, 5)
    consent_ensure = find(consent_run, r'"([^"]*)"\s*\+\s*c\.name', "consent live suggestion").group(1)

    out = []
    for sid in catalog_ids():
        if sid not in checks:
            continue
        go = checks[sid]
        sig = signals.get(sid, {})
        sig_code, deps = sig.get("code", []), sig.get("deps", [])
        signal_env = sig.get("env", [])
        e = {"id": sid, "env": [], "live": None, "deps": deps, "signal_env": signal_env}
        if go in tables:
            t = tables[go]
            if t["CheckID"] != sid:
                raise SystemExit(f"gen_services: {go} has ID {t['CheckID']}, want {sid}")
            e.update(title=t["CheckTitle"], shape="Standard", env=t.get("EnvPrefixes", []),
                     code=t["CodePatterns"] + sig_code, code_found=t["CodeFoundMsg"],
                     not_found=t["NotFoundMsg"], not_found_suggestions=t["NotFoundSuggestions"])
            if t.get("LivePatterns"):
                e["live"] = (t["LivePatterns"], t["LiveFoundMsg"], t["LiveMissingMsg"], t["LiveMissingSuggestions"])
        else:
            typ = go.rstrip("{}")
            title = go_title(srcs, typ)
            body = run_body(srcs, typ)
            e.update(title=title, code=bespoke_code.get(sid, []) + sig_code)
            if "transactionalEmailCheck{" in body:
                lit = literal_after(body, r"transactionalEmailCheck", "email literal")
                e.update(shape="TransactionalEmail", env=lit["envPrefixes"],
                         code_found=title + email_found, not_found=title + email_missing,
                         not_found_suggestions=lit["suggestions"])
            elif "consentPlatformCheck{" in body:
                lit = literal_after(body, r"consentPlatformCheck", "consent literal")
                live = go_value(all_src, lit["livePatterns"][1])
                e.update(shape=("ConsentPlatform", lit["envMissingSuggestions"]), env=[lit["envPrefix"]],
                         code_found=title + consent_code, not_found=title + consent_missing,
                         not_found_suggestions=lit["notFoundSuggestions"])
                e["live"] = (live, title + consent_live, title + consent_code_live, [consent_ensure + title + consent_ensure_end])
            elif sid == "sentry":
                files = literal_after(body, r"nextjsSentryFiles := ", "Sentry config files")
                manifest = go_value(all_src, "sentryDependencyPatterns")
                passed = find(body, r'EvidenceLevel: "source", Message: "([^"]*)"', "Sentry pass").group(1)
                warned = find(body, r'Severity: SeverityWarn,.*?Message:\s*"([^"]*)"', "Sentry warn").group(1)
                suggestions = literal_after(body, r"Suggestions: ", "Sentry suggestions")
                own = find(body, r'serviceEnvPass\(ctx, c\.ID\(\), c\.Title\(\), "(\w+)"\)', "Sentry env").group(1)
                e.update(shape=("Sentry", files, manifest), env=[own], code=go_value(all_src, "sentryCodePatterns"),
                         code_found=passed, not_found=warned, not_found_suggestions=suggestions)
            else:
                passed = [a[0] for a in call_args(body, "sourcePassed")]
                warned = call_args(body, "serviceWarned")
                if len(warned) != 1:
                    raise SystemExit(f"gen_services: {typ} warns {len(warned)} ways")
                code_at = body.index("serviceCodeMatch")
                files_at = body.find("[]string{")
                e.update(not_found=warned[0][0], not_found_suggestions=warned[0][1:])
                if files_at < 0:
                    if len(passed) != 1:
                        raise SystemExit(f"gen_services: {typ} passes {len(passed)} ways")
                    e.update(shape="CodeFirst", code_found=passed[0])
                else:
                    files = literal_after(body[files_at:], r"", "config files")
                    if code_at < files_at:
                        e.update(shape=("CodeThenFiles", files, passed[1]), code_found=passed[0])
                    else:
                        e.update(shape=("FilesThenCode", files, passed[0]), code_found=passed[1])
        e["env"] = [(p, env_names.get(p, [])) for p in e["env"]]
        e["signal_env"] = [(p, env_names.get(p, [])) for p in e["signal_env"]]
        out.append(e)
    missing = set(checks) - {e["id"] for e in out}
    if missing:
        raise SystemExit(f"gen_services: checks for services the catalog does not list: {sorted(missing)}")
    return out


def go_value(src, var):
    """The value assigned to a package-level var."""
    return literal_after(src, r"\b" + var + r" = ", var)


def rs(s):
    if any(ord(c) < 0x20 for c in s):
        raise SystemExit(f"gen_services: control character in {s!r}")
    if ("\\" in s or '"' in s) and '"#' not in s:
        return f'r#"{s}"#' if '"' in s else f'r"{s}"'
    return json.dumps(s, ensure_ascii=False)


def rs_list(items):
    return "&[" + ", ".join(rs(s) for s in items) + "]"


def rs_env(prefixes):
    return "&[" + ", ".join(f"EnvPrefix {{ prefix: {rs(p)}, names: {rs_list(n)} }}" for p, n in prefixes) + "]"


def rs_shape(shape):
    if isinstance(shape, str):
        return f"Shape::{shape}"
    kind, *rest = shape
    if kind == "ConsentPlatform":
        return f"Shape::ConsentPlatform {{ env_missing_suggestions: {rs_list(rest[0])} }}"
    if kind == "Sentry":
        return f"Shape::Sentry {{ files: {rs_list(rest[0])}, manifest: {rs_list(rest[1])} }}"
    return f"Shape::{kind} {{ files: {rs_list(rest[0])}, found: {rs(rest[1])} }}"


def render(items):
    lines = [
        "// Generated by tests/parity/gen_services.py from the service catalog",
        "// source. Do not edit by hand; run the script.",
        "",
        "use super::services::{EnvPrefix, Live, ServiceEntry, Shape};",
        "",
        "/// Every service with a check of its own, in catalog order.",
        "#[rustfmt::skip]",
        "pub const SERVICES: &[ServiceEntry] = &[",
    ]
    for e in items:
        live = "None"
        if e["live"]:
            p, found, missing, sugg = e["live"]
            live = f"Some(Live {{ patterns: {rs_list(p)}, found: {rs(found)}, missing: {rs(missing)}, missing_suggestions: {rs_list(sugg)} }})"
        lines += [
            "    ServiceEntry {",
            f"        id: {rs(e['id'])},",
            f"        title: {rs(e['title'])},",
            f"        shape: {rs_shape(e['shape'])},",
            f"        env: {rs_env(e['env'])},",
            f"        live: {live},",
            f"        code: {rs_list(e['code'])},",
            f"        deps: {rs_list(e['deps'])},",
            f"        signal_env: {rs_env(e['signal_env'])},",
            f"        code_found: {rs(e['code_found'])},",
            f"        not_found: {rs(e['not_found'])},",
            f"        not_found_suggestions: {rs_list(e['not_found_suggestions'])},",
            "    },",
        ]
    lines.append("];")
    return "\n".join(lines) + "\n"


def is_current():
    current = OUT.read_text() == render(entries())
    if not current:
        print(f"{OUT.relative_to(REPO)} is stale: run python3 tests/parity/gen_services.py")
    return current


def main():
    if sys.argv[1:] == ["--check"]:
        sys.exit(0 if is_current() else 1)
    OUT.write_text(render(entries()))


if __name__ == "__main__":
    main()
