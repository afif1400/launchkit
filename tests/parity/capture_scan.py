"""Record the Go engine's scan output for each scan parity case.

Usage: python3 tests/parity/capture_scan.py target/release/launchkit-engine

Each tests/parity/scan/<suite>.json maps a case name to its project and
flags: "files" maps a path to its text, "sized" maps a path to a byte
count of filler, and "args" are the scan flags. The script builds each
project in a temporary directory and scans it twice: "json" runs
`scan --ci --format json <args> <dir>` and "human" runs `scan <args> <dir>`
with NO_COLOR=1. It stores the exit code, stdout and stderr under the
case's "go" key, with the directory written as <project> and the
engine_revision and cli_version lines left out. The Rust test
engine::scan_tests::matches_go_on_scan_cases builds the projects the same
way.
"""
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

CASES = Path("tests/parity/scan")
UNCOMPARED = ('  "engine_revision": ', '  "cli_version": ')


def build(project, case):
    for rel, text in case.get("files", {}).items():
        path = project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    for rel, size in case.get("sized", {}).items():
        path = project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"a" * size)


def run(engine, project, args, env):
    result = subprocess.run([engine, "scan", *args, str(project)], capture_output=True, env=env, timeout=60)
    shown = lambda b: b.decode().replace(str(project), "<project>")
    stdout = "".join(l for l in shown(result.stdout).splitlines(True) if not l.startswith(UNCOMPARED))
    return {"exit": result.returncode, "stdout": stdout, "stderr": shown(result.stderr)}


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    engine = os.path.abspath(sys.argv[1])
    env = {**os.environ, "NO_COLOR": "1"}
    for path in sorted(CASES.glob("*.json")):
        cases = json.loads(path.read_text())
        for name, case in cases.items():
            with tempfile.TemporaryDirectory() as tmp:
                project = Path(tmp) / "project"
                project.mkdir()
                build(project, case)
                case["go"] = {
                    "json": run(engine, project, ["--ci", "--format", "json", *case["args"]], env),
                    "human": run(engine, project, case["args"], env),
                }
            print(name, case["go"]["json"]["exit"], case["go"]["human"]["exit"])
        path.write_text(json.dumps(cases, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
