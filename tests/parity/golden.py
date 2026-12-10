"""Recorded `launchkit` output that the parity harness compares against.

tests/parity/golden/<suite>.json maps a case key to its recorded result:
{"exit": int, "stdout": text, "stderr": text}, plus "files" for command
cases and "done" for the terminal init case. A text is a str, or
{"base64": ...} when the bytes are not UTF-8. `run.py --record` writes
them from `launchkit` alone; `run.py --golden` reads them.

The shared files are recorded on macOS. Some corpora scan differently
elsewhere (case-sensitive file systems, unreadable files a root user can
read), so a recording on another platform writes only the cases that differ
to <suite>.<sys.platform>.json, which overrides the shared file there.
"""
import base64
import hashlib
import json
from pathlib import Path
import sys

DIR = Path(__file__).resolve().parent / "golden"
STAMP = Path(__file__).resolve().parents[2] / "target" / "parity-identical"
MODE = "live"
BASE = "darwin"
_suites = {}


def text(b):
    try:
        return b.decode()
    except UnicodeDecodeError:
        return {"base64": base64.b64encode(b).decode()}


def raw(t):
    return base64.b64decode(t["base64"]) if isinstance(t, dict) else t.encode()


def path(name, platform=BASE):
    return DIR / (f"{name}.json" if platform == BASE else f"{name}.{platform}.json")


def load(file):
    return json.loads(file.read_text(encoding="utf-8")) if file.exists() else {}


def suite(name):
    if name not in _suites:
        _suites[name] = {**load(path(name)), **load(path(name, sys.platform))} if MODE == "golden" else {}
    return _suites[name]


def get(name, key):
    return suite(name).get(key)


def put(name, key, record):
    suite(name)[key] = record


def encode(result):
    return {k: text(v) if isinstance(v, bytes) else {f: text(b) for f, b in v.items()} if isinstance(v, dict) else v
            for k, v in result.items()}


def decode(record):
    return {k: raw(v) if k in ("stdout", "stderr") else {f: raw(b) for f, b in v.items()} if k == "files" else v
            for k, v in record.items()}


def save():
    DIR.mkdir(exist_ok=True)
    for name, records in _suites.items():
        if records and sys.platform != BASE:
            base = load(path(name))
            records = {k: v for k, v in records.items() if base.get(k) != v}
            if not records:
                path(name, sys.platform).unlink(missing_ok=True)
        if records:
            body = json.dumps(dict(sorted(records.items())), indent=1, ensure_ascii=False) + "\n"
            path(name, sys.platform).write_bytes(body.encode())


def build_id(binary, repos):
    """Names the build and harness a live comparison ran on: the binary,
    every harness input outside golden/, the source files the harness reads
    its check lists from, and whether the pinned repositories were included."""
    root = DIR.parents[2]
    inputs = [p for p in DIR.parent.rglob("*")
              if p.is_file() and DIR not in p.parents and "__pycache__" not in p.parts]
    inputs += [root / "src/engine/checks/mod.rs", root / "src/engine/catalog_services.rs", root / "benchmarks/parity.py"]
    digest = hashlib.sha256(Path(binary).read_bytes())
    for path in sorted(inputs):
        digest.update(path.read_bytes())
    return f"{digest.hexdigest()} repos={bool(repos)}\n"
