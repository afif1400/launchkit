"""Exercise both shipped executables on a disposable application."""
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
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
    scan = json.loads(original.read_text())
    check, = scan["checks"]
    coverage = {entry["id"]: entry for entry in scan["core_coverage"]}
    assert len(coverage) == len(scan["core_coverage"]) == 26
    assert coverage["env_parity"]["status"] == "ran"
    assert all(entry["reason"] == "Outside --only selection" for key, entry in coverage.items()
               if key != "env_parity")
    assert "1 of 26 core checks produced a verdict" in first.read_text()
    legacy = root / "legacy.json"
    del scan["core_coverage"]
    legacy.write_text(json.dumps(scan))
    assert check["finding_ids"] == ["undocumented:OTHER", "missing_value:STORE_REGION"]
    assert not check["passed"] and "STORE_REGION" in check["message"], check

    (root / ".env").write_text("STORE_REGION=test\n")
    second = Path(invoke(*options, "--baseline", legacy, expected={0}))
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
    default = json.loads(invoke("scan", "--ci", "--format", "json", expected={0, 1, 2}))
    scope = {entry["id"]: entry for entry in default["core_coverage"]}
    assert scope["ssl"]["reason"] == "No production URL configured"
    assert scope["seo_meta"]["reason"] == "No supported layout or site URL detected"
    assert scope["email_auth"]["reason"] == "Optional check disabled in preflight.yml"

    # Same check and severity, but a different variable now needs repair.
    (root / ".env.example").write_text("KEY_A=\nKEY_B=\n")
    (root / ".env").write_text("KEY_B=one\n")
    before_swap = Path(invoke(*options, expected={1})).with_name("scan.json")
    (root / ".env").write_text("KEY_A=two\n")
    after_swap = Path(invoke(*options, "--baseline", before_swap, "--gate-changes", expected={1}))
    assert "New finding" in after_swap.read_text() and "missing_value:KEY_B" in after_swap.read_text()
    after_json = after_swap.with_name("scan.json")
    result, = json.loads(after_json.read_text())["checks"]
    assert result["finding_ids"] == ["missing_value:KEY_B"]
    (root / ".env").write_text("KEY_A=changed\n")
    invoke(*options, "--baseline", after_json, "--gate-changes", expected={0})
    (root / ".env").write_text("KEY_B=present\nKEY_A=changed\n")
    invoke(*options, "--baseline", after_json, "--gate-changes", expected={0})

    # An unreadable baseline has no confirmed findings to grandfather in.
    env = root / ".env"
    env.unlink()
    env.mkdir()
    unreadable = Path(invoke(*options, expected={1})).with_name("scan.json")
    assert json.loads(unreadable.read_text())["checks"][0]["inconclusive"]
    env.rmdir()
    env.write_text("OTHER=value\n")
    confirmed = Path(invoke(*options, "--baseline", unreadable, "--gate-changes", expected={1}))
    assert "missing_value:KEY_B" in confirmed.read_text()

    # A legacy warning lacks the identities needed to classify a replacement.
    legacy_scan = json.loads(before_swap.read_text())
    legacy_scan["checks"][0].pop("finding_ids")
    legacy.write_text(json.dumps(legacy_scan))
    (root / ".env").write_text("KEY_A=two\n")
    invoke(*options, "--baseline", legacy, "--gate-changes", expected={0})

    # Initialize a separate app so service detection sees an example-only key.
    root = Path(temporary) / "mailer"
    root.mkdir()
    (root / ".env.example").write_text("RESEND_API_KEY=\n")
    invoke("init", "--yes", expected={0})
    for level, label in [("documented", "key name documented"), ("configured_locally", "value set locally")]:
        report = Path(invoke("review", ".", "--only", "resend", "--history-dir", history, expected={0}))
        service, = json.loads(report.with_name("scan.json").read_text())["checks"]
        assert service["evidence_level"] == level and label in report.read_text()
        (root / ".env").write_text("RESEND_API_KEY=local-test-value\n")

    print("Verified installation, initialization, detection, repair, comparison and history.")

    class Site(BaseHTTPRequestHandler):
        key_status = 404

        def do_GET(self):
            key_request = self.path.endswith(".txt")
            self.send_response(self.key_status if key_request else 200)
            if key_request and self.key_status == 200:
                self.send_header("Cf-Mitigated", "challenge")
            self.end_headers()
            self.wfile.write(b"<html><title>Fixture</title></html>")

        def log_message(self, *args):
            pass

    with HTTPServer(("127.0.0.1", 0), Site) as site:
        worker = Thread(target=site.serve_forever, daemon=True)
        worker.start()
        try:
            (root / "preflight.yml").write_text(
                f"projectName: sample\nstack: static\nurls:\n  production: http://127.0.0.1:{site.server_port}\n"
                "services:\n  cookiebot:\n    declared: true\nchecks:\n  indexNow:\n    enabled: true\n    key: fixture123\n")
            (root / ".env.example").write_text("COOKIEBOT_CBID=\n")
            for status, probe in [(404, "key_not_served"), (200, "unavailable")]:
                Site.key_status = status
                report = Path(invoke("review", ".", "--only", "index_now,cookiebot", "--history-dir", history, expected={1}))
                checks = {c["id"]: c for c in json.loads(report.with_name("scan.json").read_text())["checks"]}
                assert checks["index_now"]["live_probe"] == probe
                assert checks["cookiebot"]["evidence_level"] == "documented"
                assert "key documented in .env.example" in checks["cookiebot"]["message"]
                assert ("Evidence: live response" if status == 404 else "bot challenge") in report.read_text()
        finally:
            site.shutdown()
            worker.join()
