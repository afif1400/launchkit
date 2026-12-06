"""Record the Go engine's config-load stderr and exit code for each parity case.

Usage: python3 tests/parity/capture_config.py target/release/launchkit-engine

Each tests/parity/config/<suite>.json maps a case name to its input and
the Go engine's output. The script builds each case as a project in a
temporary directory, scans it with and without --ci, stores the output
under the case's "go" key as if the project were tests/parity/config/<case>,
and records where the goldens came from in tests/parity/GOLDEN_SOURCE. The
Rust parity test builds the projects the same way.

A case's input is one of: "yaml", the file's text; "yaml_base64", its bytes;
"symlink_to", a name preflight.yml links to, holding "yaml"; "file":
"directory" or "missing"; or "recipe", a list of parts: a string is itself,
{"repeat": n, "of": parts} is its parts n times, and {"index": k} is the
enclosing repeat's count so far plus k. Stderr over 16 KiB is stored as
its length and SHA-256.
"""
import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CASES = Path("tests/parity/config")
SOURCE = Path("tests/parity/GOLDEN_SOURCE")
DIGEST_ABOVE = 16 << 10
RECIPE_NUMBERS = 1 << 32


def number(value):
    if type(value) is not int or not 0 <= value < RECIPE_NUMBERS:
        sys.exit(f"recipe number {value!r} is not an integer from 0 to 2**32 - 1")
    return value


def unsigned(text):
    # json reads -0 as 0; serde_json reads it as -0.0, which Rust rejects.
    if text.startswith("-"):
        sys.exit(f"recipe number {text} is not an integer from 0 to 2**32 - 1")
    return int(text)


def load_recipe(text):
    return json.loads(text, parse_int=unsigned)


def expand(parts, index=0):
    if type(parts) is not list:
        sys.exit(f"recipe parts {parts!r} are not a list")
    out = []
    for part in parts:
        if isinstance(part, str):
            out.append(part)
        elif "repeat" in part:
            out.extend(expand(part["of"], i) for i in range(number(part["repeat"])))
        else:
            out.append(str(number(index + number(part["index"]))))
    return "".join(out)


def output(exit, stderr):
    if len(stderr) <= DIGEST_ABOVE:
        return {"exit": exit, "stderr": stderr.decode()}
    return {"exit": exit, "stderr_bytes": len(stderr),
            "stderr_sha256": hashlib.sha256(stderr).hexdigest()}


def scan(engine, project, env, case):
    golden = {}
    for mode, flags in (("ci", ["--ci"]), ("local", [])):
        result = subprocess.run(
            [engine, "scan", *flags, "--format", "json", "--only", "debug_statements", project],
            capture_output=True, env=env, check=False)
        stderr = result.stderr.replace(project.encode(), case.encode())
        golden[mode] = output(result.returncode, stderr)
    return golden


def build(project, case):
    project.mkdir()
    file = project / "preflight.yml"
    if "recipe" in case:
        file.write_bytes(expand(case["recipe"]).encode("utf-8"))
    elif "yaml_base64" in case:
        file.write_bytes(base64.b64decode(case["yaml_base64"], validate=True))
    elif "symlink_to" in case:
        (project / case["symlink_to"]).write_bytes(case["yaml"].encode("utf-8"))
        file.symlink_to(case["symlink_to"])
    elif "yaml" in case:
        file.write_bytes(case["yaml"].encode("utf-8"))
    elif case.get("file") == "directory":
        file.mkdir()
    elif case.get("file") != "missing":
        sys.exit(f"{project.name} has no input")


def capture(engine, name, case, env):
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / name
        build(project, case)
        return scan(engine, project.as_posix(), env, (CASES / name).as_posix())


def load_suite(path):
    return json.loads(path.read_text(encoding="utf-8"), parse_int=unsigned)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    engine = Path(sys.argv[1]).resolve()
    os.chdir(ROOT)
    env = {**os.environ, "PREFLIGHT_NO_UPDATE_CHECK": "1"}
    count = 0
    for path in sorted(CASES.glob("*.json")):
        if path.name.endswith(".rust.json"):
            continue
        suite = load_suite(path)
        for name, case in suite.items():
            case["go"] = capture(engine, name, case, env)
            print(name, case["go"]["ci"]["exit"], case["go"]["local"]["exit"])
        count += len(suite)
        text = json.dumps(suite, indent=1, ensure_ascii=False, sort_keys=True) + "\n"
        path.write_bytes(text.encode("utf-8"))
    commit = subprocess.run(["git", "log", "-1", "--format=%H", "--", "engine"],
                            capture_output=True, text=True, check=True).stdout.strip()
    yaml = re.search(r"gopkg\.in/yaml\.v3 (\S+)", Path("engine/go.mod").read_text()).group(1)
    others = [line for line in SOURCE.read_text().splitlines(True) if not line.startswith(("engine ", "gopkg.in/", "cases "))]
    SOURCE.write_bytes((f"engine {commit}\ngopkg.in/yaml.v3 {yaml}\ncases {count}\n" + "".join(others)).encode())


if __name__ == "__main__":
    main()
