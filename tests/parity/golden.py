"""Recorded `launchkit` output that the parity harness compares against.

tests/parity/golden/<suite>.json maps a case key to its recorded result:
{"exit": int, "stdout": text, "stderr": text}, plus "files" for command
cases and "done" for the terminal init case. A text is a str, or
{"base64": ...} when the bytes are not UTF-8. `run.py --record` writes
them from `launchkit` alone; `run.py --golden` reads them.
"""
import base64
import hashlib
import json
from pathlib import Path

DIR = Path(__file__).resolve().parent / "golden"
STAMP = Path(__file__).resolve().parents[2] / "target" / "parity-identical"
MODE = "live"
_suites = {}


def text(b):
    try:
        return b.decode()
    except UnicodeDecodeError:
        return {"base64": base64.b64encode(b).decode()}


def raw(t):
    return base64.b64decode(t["base64"]) if isinstance(t, dict) else t.encode()


def suite(name):
    if name not in _suites:
        path = DIR / f"{name}.json"
        _suites[name] = json.loads(path.read_text(encoding="utf-8")) if MODE == "golden" and path.exists() else {}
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
        if records:
            body = json.dumps(dict(sorted(records.items())), indent=1, ensure_ascii=False) + "\n"
            (DIR / f"{name}.json").write_bytes(body.encode())


def build_id(binary, repos):
    """Names the build and harness a live comparison ran on: the binary,
    every harness file, and whether the pinned repositories were included."""
    digest = hashlib.sha256(Path(binary).read_bytes())
    for path in sorted(Path(__file__).resolve().parent.glob("*.py")):
        digest.update(path.read_bytes())
    return f"{digest.hexdigest()} repos={bool(repos)}\n"
