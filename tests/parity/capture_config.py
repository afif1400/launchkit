"""Record the Go engine's config-load stderr and exit code for each parity case.

Usage: python3 tests/parity/capture_config.py target/release/launchkit-engine

Each directory under tests/parity/config is a project. The script scans it
with and without --ci and writes golden.json beside its preflight.yml, then
records where the goldens came from in tests/parity/GOLDEN_SOURCE. The Rust
loader's test reads these files.
"""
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
OVERSIZED_BYTES = (8 << 20) + 1


def scan(engine, project, env):
    golden = {}
    for mode, flags in (("ci", ["--ci"]), ("local", [])):
        result = subprocess.run(
            [engine, "scan", *flags, "--format", "json", "--only", "debug_statements", project],
            capture_output=True, env=env, check=False)
        golden[mode] = {"exit": result.returncode, "stderr": result.stderr.decode()}
    return golden


def capture(engine, case, env):
    if case.name == "oversized":
        with tempfile.TemporaryDirectory() as tmp:
            project = Path(tmp) / case.name
            project.mkdir()
            (project / "preflight.yml").write_bytes(b"#" * OVERSIZED_BYTES)
            golden = scan(engine, project.as_posix(), env)
            for result in golden.values():
                result["stderr"] = result["stderr"].replace(project.as_posix(), case.as_posix())
            return golden
    if case.name == "symlinked_file" and os.name != "nt" and not (case / "preflight.yml").is_symlink():
        sys.exit(f"{case}/preflight.yml lost its symlink; restore it with git checkout")
    return scan(engine, case.as_posix(), env)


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
