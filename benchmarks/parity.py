"""Compare two release-built engines on deterministic check-level labels (macOS/Linux)."""
import argparse
from collections import Counter
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory, TemporaryFile
from threading import Thread
from time import perf_counter_ns


LOCAL = ("env_parity", "debug_statements", "license", "resend")
CONFIG = """projectName: fixture
stack: static
checks:
  license:
    enabled: true
  envParity:
    enabled: true
services:
  resend:
    declared: true
"""
# One independently labeled check per cell. A finding means action is warranted.
LABELS = {
    "clean": ["pass"] * 4,
    "broken": ["finding"] * 4,
    "literal": ["pass"] * 4,
    "oversized": ["pass", "finding", "pass", "pass"],
}


def fixture(path, case, files=0):
    path.mkdir()
    (path / "preflight.yml").write_text(CONFIG)
    (path / ".env.example").write_text("REGION=\n")
    source = "export const region = 'east';\n"
    if case == "broken":
        (path / ".env").write_text("OTHER=east\n")
        source = "console.log('debug');\n"
    else:
        keys = "REGION=east\nRESEND_API_KEY=local-fixture-value\n"
        (path / ".env").write_text(keys)
        (path / ".env.example").write_text("REGION=\nRESEND_API_KEY=\n")
        (path / "LICENSE").write_text("MIT License\n")
    if case == "literal":
        source = "export const help = 'Example: console.log(1)';\n"
    if case == "oversized":
        source = ("// padding for file-size boundary\n" * 85000) + "console.log('debug');\n"
    (path / "app.js").write_text(source)
    for index in range(files):
        (path / f"module{index}.js").write_text(source * 100)


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        key_request = self.path == "/fixture123.txt"
        status = 404 if key_request and self.server.mode == "missing" else 200
        self.send_response(status)
        if key_request and self.server.mode == "challenge":
            self.send_header("Cf-Mitigated", "challenge")
        self.end_headers()
        self.wfile.write(b"fixture123" if key_request and self.server.mode == "served" else b"<html>Fixture</html>")

    def log_message(self, *args):
        pass


def scan(engine, cwd, ids):
    args = [engine, "scan", "--ci", "--format", "json", "--only", ",".join(ids)]
    # Use files so a full pipe cannot block wait4. Measure one engine process per run.
    with TemporaryFile() as out, TemporaryFile() as err:
        start = perf_counter_ns()
        with subprocess.Popen(args, cwd=cwd, stdout=out, stderr=err,
                              env={**os.environ, "PREFLIGHT_NO_UPDATE_CHECK": "1"}) as proc:
            _, status, usage = os.wait4(proc.pid, 0)
            elapsed = (perf_counter_ns() - start) / 1e6
            proc.returncode = os.waitstatus_to_exitcode(status)
            if proc.returncode not in (0, 1, 2):
                err.seek(0)
                raise RuntimeError((args, proc.returncode, err.read().decode()))
        out.seek(0)
        report = json.load(out)
    checks = report["checks"]
    if sorted(c["id"] for c in checks) != sorted(ids):
        raise ValueError(("unexpected coverage", checks))
    verdicts = {c["id"]: ("skipped" if c.get("skipped") else "unknown" if c.get("inconclusive")
                          else "pass" if c["passed"] else "finding") for c in checks}
    rss_mib = usage.ru_maxrss / (1024 ** 2 if sys.platform == "darwin" else 1024)
    return verdicts, elapsed, rss_mib


def measure(root, engines):
    samples = {name: {"first": [], "repeat": [], "peak": []} for name in engines}
    for block in range(6):
        order = list(engines) if block % 2 == 0 else list(reversed(engines))
        for name in order:
            path = root / f"perf-{block}-{name}"
            fixture(path, "clean", files=200)
            for iteration in range(4):
                results, ms, peak = scan(engines[name], path, LOCAL)
                if set(results.values()) != {"pass"}:
                    raise ValueError(results)
                row = samples[name]
                row["repeat" if iteration else "first"].append(ms)
                row["peak"].append(peak)
    return {name: {"first_ms": round(median(row["first"]), 2),
                   "repeat_ms": round(median(row["repeat"]), 2),
                   "peak_MiB": round(max(row["peak"]), 2)} for name, row in samples.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("upstream", "launchkit_engine"):
        parser.add_argument(name, type=Path)
    engines = {name: path.resolve() for name, path in vars(parser.parse_args()).items()}
    totals = {name: Counter() for name in engines}
    differences = []
    with TemporaryDirectory() as temp, HTTPServer(("127.0.0.1", 0), Site) as server:
        root = Path(temp)
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            for case, labels in {**LABELS, "served": ["pass"], "missing": ["finding"],
                                 "challenge": ["unknown"]}.items():
                path = root / case
                if case in LABELS:
                    fixture(path, case)
                    ids = LOCAL
                else:
                    path.mkdir()
                    server.mode = case
                    ids = ["index_now"]
                    (path / "preflight.yml").write_text(
                        f"projectName: fixture\nstack: static\nurls:\n  production: http://127.0.0.1:{server.server_port}\n"
                        "checks:\n  indexNow:\n    enabled: true\n    key: fixture123\n")
                for name, engine in engines.items():
                    verdicts, _, _ = scan(engine, path, ids)
                    for check, expected in zip(ids, labels, strict=True):
                        actual = verdicts[check]
                        totals[name][f"{expected} -> {actual}"] += 1
                        if actual != expected:
                            differences.append([name, case, check, expected, actual])
        finally:
            server.shutdown()
            worker.join()
        print(json.dumps({"labels": totals, "mismatches": differences,
                          "performance": measure(root, engines)}, indent=2))


if __name__ == "__main__":
    main()
