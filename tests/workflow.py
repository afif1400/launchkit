"""Exercise both shipped executables on a disposable application."""
import json
import os
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory

binary = Path(__file__).resolve().parents[1] / "target/release/launchkit"
if os.name == "nt":
    binary = binary.with_suffix(".exe")

with TemporaryDirectory() as temporary:
    root = Path(temporary) / "store"
    root.mkdir()
    history = Path(temporary) / "reports"

    def invoke(*args, expected):
        result = run([binary, *args], cwd=root, text=True, capture_output=True,
                     env={**os.environ, "PREFLIGHT_NO_UPDATE_CHECK": "1"})
        assert result.returncode in expected, (args, result.returncode, result.stdout, result.stderr)
        return result.stdout.strip()

    for _ in range(2):
        invoke("skill", expected={0})
    assert (root / ".agents/skills/launch-review/SKILL.md").is_file()
    invoke("init", "--yes", expected={0})
    (root / ".env.example").write_text("STORE_REGION=\n")
    (root / ".env").write_text("OTHER=value\n")
    options = ["review", ".", "--only", "env_parity", "--history-dir", history]
    first = Path(invoke(*options, expected={1, 2}))
    original = first.with_name("scan.json")
    check, = json.loads(original.read_text())["checks"]
    assert not check["passed"] and "STORE_REGION" in check["message"], check

    (root / ".env").write_text("STORE_REGION=test\n")
    second = Path(invoke(*options, "--baseline", original, expected={0}))
    assert "previously " in second.read_text() and "Selected checks passed" in second.read_text()
    assert invoke("runs", history, expected={0}).splitlines() == [str(second), str(first)]
    assert json.loads(second.with_name("scan.json").read_text())["checks"][0]["passed"]
    unchanged = invoke(*options, "--baseline", second.with_name("scan.json"), "--gate-changes", expected={0})
    (root / ".env").write_text("OTHER=value\n")
    regression = invoke(*options, "--baseline", second.with_name("scan.json"), "--gate-changes", expected={1, 2})
    existing = invoke(*options, "--baseline", original, "--gate-changes", expected={0})
    assert all(Path(report).exists() for report in (unchanged, regression, existing))
    invoke("review", ".", "--only", "unknown-rule", "--history-dir", history, expected={64})
    assert len(list(history.iterdir())) == 5
    print("Verified installation, initialization, detection, repair, comparison and history.")
