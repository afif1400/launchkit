"""Compare `launchkit __scan` with the Go engine on every ported check.

Run from the repository root after `make build`:

    python3 tests/parity/run.py [--skip-repos | --repos-dir DIR] [--runs N]

Each corpus is scanned by both engines with `--only` set to the checks in
src/engine/checks/mod.rs's PORTED table, twice: `--ci --format json` and
the human report with NO_COLOR=1. The exit code, stdout (less the
engine_revision and cli_version lines) and stderr must be byte-identical.
A Ctrl-C one second into a slow scan must print `Scan cancelled.` and exit
130 in both. Every engine process is killed past 2 GiB RSS or 30 s.

--runs N times both engines N times on each pinned repository, alternating
which runs first, and fails when Rust's median wall time or peak RSS is
above Go's.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
from statistics import median
from tempfile import TemporaryDirectory, TemporaryFile
import threading
import time

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import corpora  # noqa: E402

BIN = corpora.REPO / "target" / "release"
EXE = ".exe" if os.name == "nt" else ""
ENGINES = {"go": [str(BIN / f"launchkit-engine{EXE}"), "scan"], "rust": [str(BIN / f"launchkit{EXE}"), "__scan"]}
UNCOMPARED = (b'  "engine_revision": ', b'  "cli_version": ')
LIMIT_MIB, LIMIT_S = 2048, 30
ENV = {**os.environ, "NO_COLOR": "1", "PREFLIGHT_NO_UPDATE_CHECK": "1"}


def ported():
    table = (corpora.REPO / "src/engine/checks/mod.rs").read_text().split("const PORTED")[1].split("];")[0]
    return ",".join(re.findall(r'id: "(\w+)"', table))


def rss_mib(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    return int(out) // 1024 if out else 0


def run(cmd, cwd, interrupt_after=None):
    """One guarded run: (exit, stdout, stderr, wall ms, peak RSS MiB or None)."""
    with TemporaryFile() as out, TemporaryFile() as err:
        group = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {"start_new_session": True}
        start = time.perf_counter()
        proc = subprocess.Popen(cmd, cwd=cwd, stdout=out, stderr=err, env=ENV, **group)
        done = threading.Event()
        killed = []

        def guard():
            sent = False
            while not done.wait(0.2):
                elapsed = time.perf_counter() - start
                if interrupt_after is not None and not sent and elapsed >= interrupt_after:
                    sent = True
                    os.kill(proc.pid, signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGINT)
                # ponytail: RSS is read with ps, so Windows runs only get the time limit.
                over = elapsed > LIMIT_S or (os.name != "nt" and rss_mib(proc.pid) > LIMIT_MIB)
                if over and not done.is_set():
                    killed.append(f"{elapsed:.1f} s")
                    proc.kill()
                    return

        watcher = threading.Thread(target=guard, daemon=True)
        watcher.start()
        if os.name == "nt":
            code, peak = proc.wait(), None
        else:
            _, status, usage = os.wait4(proc.pid, 0)
            proc.returncode = code = os.waitstatus_to_exitcode(status)
            peak = usage.ru_maxrss / (1024 ** 2 if sys.platform == "darwin" else 1024)
        wall = (time.perf_counter() - start) * 1000
        done.set()
        watcher.join()
        if killed:
            raise RuntimeError(f"{cmd} in {cwd}: killed by the guard after {killed[0]}")
        out.seek(0)
        err.seek(0)
        stdout = b"".join(line for line in out.read().splitlines(True) if not line.startswith(UNCOMPARED))
        return code, stdout, err.read(), wall, peak


def compare(name, path, only):
    same = True
    for mode, extra in (("json", ["--ci", "--format", "json"]), ("human", [])):
        go, rust = (run([*ENGINES[e], "--only", only, *extra, "."], path)[:3] for e in ("go", "rust"))
        if go != rust:
            same = False
            print(f"   {name} {mode}: go exit {go[0]}, rust exit {rust[0]}")
            for label, g, r in (("stdout", go[1], rust[1]), ("stderr", go[2], rust[2])):
                if g != r:
                    print(f"     {label} go:   {g[:400]!r}\n     {label} rust: {r[:400]!r}")
    print(f"{name:40} {'identical' if same else 'DIFF'}", flush=True)
    return same


def cancel(path, only):
    """Ctrl-C one second into a scan: both engines say so and exit 130."""
    results = {e: run([*ENGINES[e], "--only", only, "--ci", "--format", "json", "."], path, 1.0) for e in ENGINES}
    ok = all(r[0] == 130 and r[1] == b"" and r[2].endswith(b"Scan cancelled.\n") for r in results.values())
    for e, r in results.items():
        print(f"   {e}: exit {r[0]} after {r[3]:.0f} ms, stderr {r[2][-80:]!r}")
    print(f"{'cancel-' + path.name:40} {'identical' if ok else 'DIFF'}", flush=True)
    return ok


def perf(repos, only, runs):
    print(f"\nperf: {runs} runs each, --only {only}, median wall ms and peak RSS MiB")
    print(f"{'repository':24} {'go ms':>9} {'rust ms':>9} {'go MiB':>8} {'rust MiB':>8}")
    ok = True
    for name, path in repos.items():
        walls, peaks, outputs = {"go": [], "rust": []}, {"go": [], "rust": []}, set()
        for i in range(runs):
            for e in ("go", "rust") if i % 2 == 0 else ("rust", "go"):
                code, stdout, _, wall, peak = run([*ENGINES[e], "--only", only, "--ci", "--format", "json", "."], path)
                outputs.add((code, stdout))
                walls[e].append(wall)
                peaks[e].append(peak)
        go_ms, rust_ms = median(walls["go"]), median(walls["rust"])
        go_mib, rust_mib = max(peaks["go"]), max(peaks["rust"])
        row_ok = len(outputs) == 1 and rust_ms <= go_ms and rust_mib <= go_mib
        ok &= row_ok
        print(f"{name:24} {go_ms:9.1f} {rust_ms:9.1f} {go_mib:8.1f} {rust_mib:8.1f} {'ok' if row_ok else 'FAIL'}")
    return ok


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--skip-repos", action="store_true", help="leave out the pinned repositories")
    parser.add_argument("--repos-dir", type=Path, help="where the pinned repositories are fetched and kept")
    parser.add_argument("--runs", type=int, default=0, help="timed runs per engine on each pinned repository")
    opts = parser.parse_args()
    only = ported()

    with TemporaryDirectory() as temp:
        tmp = Path(temp).resolve()
        try:
            found = {**corpora.build_parity(tmp / "corpus"), **corpora.build_generated(tmp / "corpus")}
            found.update(corpora.build_self(tmp)[0])
            found.update(corpora.build_config(tmp / "config"))
            repos = {} if opts.skip_repos else corpora.build_repos((opts.repos_dir or tmp / "repos").resolve())
            found.update(repos)
            results = [compare(name, path, only) for name, path in found.items()]
            results.append(cancel(corpora.build_slow(tmp), only))
            fast = perf(repos, only, opts.runs) if opts.runs and repos else True
        finally:
            # chmod 000 paths would stop TemporaryDirectory's cleanup.
            for p in tmp.rglob("locked*"):
                p.chmod(0o755)
            shutil.rmtree(tmp / "slow", ignore_errors=True)
    print(f"identical: {sum(results)}/{len(results)}")
    sys.exit(0 if all(results) and fast else 1)


if __name__ == "__main__":
    main()
