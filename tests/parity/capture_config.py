"""Record the Go engine's config-load stderr and exit code for each parity case.

Usage: python3 tests/parity/capture_config.py target/release/launchkit-engine

Each directory under tests/parity/config is a project. The script scans it
with and without --ci and writes golden.json beside its preflight.yml, then
records where the goldens came from in tests/parity/GOLDEN_SOURCE. The Rust
loader's test reads these files.

A large case holds recipe.json instead of preflight.yml; the script builds
the file in a temporary project of the same name (see expand). Stderr over
16 KiB is stored as its length and SHA-256.
"""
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


def expand(parts, index=0):
    """A recipe's text: a string is itself, {"repeat": n, "of": parts} is
    its parts n times, and {"index": k} is the enclosing repeat's count so
    far plus k. The Rust parity test expands recipes the same way."""
    out = []
    for part in parts:
        if isinstance(part, str):
            out.append(part)
        elif "repeat" in part:
            out.extend(expand(part["of"], i) for i in range(part["repeat"]))
        else:
            out.append(str(index + part["index"]))
    return "".join(out)


def output(exit, stderr):
    if len(stderr) <= DIGEST_ABOVE:
        return {"exit": exit, "stderr": stderr.decode()}
    return {"exit": exit, "stderr_bytes": len(stderr),
            "stderr_sha256": hashlib.sha256(stderr).hexdigest()}


def scan(engine, project, env, case):
    """Both runs of one project, with its path written as the case's."""
    golden = {}
    for mode, flags in (("ci", ["--ci"]), ("local", [])):
        result = subprocess.run(
            [engine, "scan", *flags, "--format", "json", "--only", "debug_statements", project],
            capture_output=True, env=env, check=False)
        stderr = result.stderr.replace(project.encode(), case.encode())
        golden[mode] = output(result.returncode, stderr)
    return golden


def capture(engine, case, env):
    recipe = case / "recipe.json"
    if recipe.exists():
        with tempfile.TemporaryDirectory() as tmp:
            project = Path(tmp) / case.name
            project.mkdir()
            (project / "preflight.yml").write_text(expand(json.loads(recipe.read_text())))
            return scan(engine, project.as_posix(), env, case.as_posix())
    if case.name == "symlinked_file" and os.name != "nt" and not (case / "preflight.yml").is_symlink():
        sys.exit(f"{case}/preflight.yml lost its symlink; restore it with git checkout")
    return scan(engine, case.as_posix(), env, case.as_posix())


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    engine = Path(sys.argv[1]).resolve()
    os.chdir(ROOT)
    env = {**os.environ, "PREFLIGHT_NO_UPDATE_CHECK": "1"}
    cases = sorted(p for p in CASES.iterdir() if p.is_dir())
    for case in cases:
        golden = capture(engine, case, env)
        (case / "golden.json").write_text(json.dumps(golden, indent=2, ensure_ascii=False) + "\n")
        print(case.name, golden["ci"]["exit"], golden["local"]["exit"])
    commit = subprocess.run(["git", "log", "-1", "--format=%H", "--", "engine"],
                            capture_output=True, text=True, check=True).stdout.strip()
    yaml = re.search(r"gopkg\.in/yaml\.v3 (\S+)", Path("engine/go.mod").read_text()).group(1)
    SOURCE.write_text(f"engine {commit}\ngopkg.in/yaml.v3 {yaml}\ncases {len(cases)}\n")


main()
