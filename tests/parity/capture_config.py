"""Record the Go engine's config-load stderr and exit code for each parity case.

Usage: python3 tests/parity/capture_config.py target/release/launchkit-engine

Each directory under tests/parity/config is a project. The script scans it
with and without --ci and writes golden.json beside its preflight.yml. The
Rust loader's test reads these files.
"""
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CASES = Path("tests/parity/config")
OVERSIZED_BYTES = (8 << 20) + 1


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    engine = Path(sys.argv[1]).resolve()
    os.chdir(ROOT)
    (CASES / "oversized" / "preflight.yml").write_bytes(b"#" * OVERSIZED_BYTES)
    env = {**os.environ, "PREFLIGHT_NO_UPDATE_CHECK": "1"}
    for case in sorted(p for p in CASES.iterdir() if p.is_dir()):
        golden = {}
        for mode, flags in (("ci", ["--ci"]), ("local", [])):
            result = subprocess.run(
                [engine, "scan", *flags, "--format", "json", "--only", "debug_statements", case.as_posix()],
                capture_output=True, env=env, check=False)
            golden[mode] = {"exit": result.returncode, "stderr": result.stderr.decode()}
        (case / "golden.json").write_text(json.dumps(golden, indent=2, ensure_ascii=False) + "\n")
        print(case.name, golden["ci"]["exit"], golden["local"]["exit"])


main()
