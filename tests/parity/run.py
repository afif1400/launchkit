"""Compare `launchkit __scan` with the Go engine on every ported check.

Run from the repository root after `make build`:

    python3 tests/parity/run.py [--skip-repos | --repos-dir DIR] [--runs N]

Each corpus is scanned by both engines with `--only` set to the checks in
src/engine/checks/mod.rs's PORTED table and the services in
src/engine/catalog_services.rs, three times: `--ci --format json`, and
the human report with NO_COLOR=1 without and with --verbose. The exit code, stdout and stderr must be
byte-identical, except that the JSON report may carry or leave out the
top-level engine_revision and cli_version strings (Go reads the revision
from its build info; Rust leaves it out). Exits 0 to 2 must carry a report
(valid JSON in JSON mode) and 64 counts only where the config golden
expects it, or, under --only, where both engines say no enabled check
matches; any other exit, a signal death, or a run over 2 GiB RSS or 30 s
is a DIFF. A Ctrl-C one second into a slow scan, and one while a large
config loads, must print exactly `Scan cancelled.` and exit 130 in both.

Audit tools are stubs that print recorded output: every corpus has a clean
stub for each tool first on PATH, and each vulnerability corpus has only its
own stubs on PATH, so no real audit tool runs. A Ctrl-C while a stub hangs
must cancel the scan the same way.

Corpora with a staging or production URL point it at site.py, a local
fixture site run.py starts on 127.0.0.1 and stops at the end, so no scan
reaches any other host. Every run gets LAUNCHKIT_DNS_SERVER set to zone.py,
a fixture DNS zone on 127.0.0.1, so Rust's email_auth lookups ask nothing
else. The Go engine always asks the system resolver, so the email_auth
corpora that look anything up are labeled instead: Rust alone scans each
with `--only email_auth`, and its JSON result and exit code must equal the
label in corpora.MAIL_CASES, and its human report must show them.
It also fails when src/engine/catalog_services.rs is not what
tests/parity/gen_services.py writes. The command cases in
tests/parity/commands.py run last.

--runs N times both engines N times on each pinned repository, alternating
which runs first, and fails when Rust's median wall time or peak RSS is
above Go's.

--golden runs only `launchkit __scan` and compares each case with its
recorded output in tests/parity/golden (see golden.py), with the same
checks. Before either side is compared, the corpus directory is written as
<project>, the temp directory as <tmp>, and each fixture port as <site>,
<tls>, <dead> or <zone>. known_differences.json does not apply: the cases
it lists are recorded too, and must match. Pinned repositories are
compared only with --repos-dir, and only those already in it.

--record writes those files from `launchkit __scan`. It refuses to run
unless a live comparison of this build and harness was identical (the
stamp in target/parity-identical).
"""
import argparse
import importlib.util
from json import dumps, loads
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
from statistics import median
from tempfile import TemporaryDirectory, TemporaryFile
import threading
import time
from typing import NamedTuple

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import commands  # noqa: E402
import corpora  # noqa: E402
import gen_services  # noqa: E402
import golden  # noqa: E402

_spec = importlib.util.spec_from_file_location("fixture_site", HERE / "site.py")
fixture_site = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(fixture_site)
import zone as fixture_zone  # noqa: E402

BIN = corpora.REPO / "target" / "release"
EXE = ".exe" if os.name == "nt" else ""
ENGINES = {"go": [str(BIN / f"launchkit-engine{EXE}"), "scan"], "rust": [str(BIN / f"launchkit{EXE}"), "__scan"]}
METADATA = re.compile(rb'^  "(?:engine_revision|cli_version)": "(?:[^"\\\n]|\\.)*",\n', re.M)
REPORTED = {0, 1, 2}
CANCELLED = b"\nScan cancelled.\n"
NO_MATCH = b"no enabled checks match --only"
LIMIT_MIB, LIMIT_S = 2048, 30
ENV = {**os.environ, "NO_COLOR": "1", "PREFLIGHT_NO_UPDATE_CHECK": "1"}
# Per-run text written as a fixed token: the temp directory and the fixture ports.
PLACES = []
SHOWN = {"go": "go", "rust": "rust"}
REPO_KEYS = {f"repo-{name}": f"repo-{name}@{sha}" for name, _, sha in corpora.REPOS}

if os.name == "nt":
    import ctypes
    from ctypes import wintypes

    class MemoryCounters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                    ("PeakWorkingSetSize", ctypes.c_size_t), *((f"rest{i}", ctypes.c_size_t) for i in range(7))]

    memory_info = ctypes.WinDLL("kernel32", use_last_error=True).K32GetProcessMemoryInfo
    memory_info.argtypes = (wintypes.HANDLE, ctypes.POINTER(MemoryCounters), wintypes.DWORD)

    def peak_mib(proc):
        counters = MemoryCounters(cb=ctypes.sizeof(MemoryCounters))
        if not memory_info(int(proc._handle), ctypes.byref(counters), counters.cb):
            raise ctypes.WinError(ctypes.get_last_error())
        return counters.PeakWorkingSetSize / 2 ** 20
else:
    def peak_mib(proc):
        try:
            out = subprocess.run(["ps", "-o", "rss=", "-p", str(proc.pid)], capture_output=True, text=True).stdout.strip()
        except OSError:
            return 0
        return int(out) / 1024 if out else 0


class Result(NamedTuple):
    code: int
    stdout: bytes
    stderr: bytes
    wall_ms: float
    peak_mib: float
    killed: str


def ported():
    table = (corpora.REPO / "src/engine/checks/mod.rs").read_text().split("const PORTED")[1].split("];")[0]
    return ",".join(re.findall(r'id: "(\w+)"', table) + corpora.SERVICE_IDS)


def run(cmd, cwd, interrupt_after=None, env=None):
    with TemporaryFile() as out, TemporaryFile() as err:
        group = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {"start_new_session": True}
        start = time.perf_counter()
        proc = subprocess.Popen(cmd, cwd=cwd, stdout=out, stderr=err, env=env or ENV, **group)
        done = threading.Event()
        killed = []

        def guard():
            pending = interrupt_after is not None
            while not done.wait(0.05 if pending else 0.2):
                elapsed = time.perf_counter() - start
                if pending and elapsed >= interrupt_after:
                    pending = False
                    os.kill(proc.pid, signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGINT)
                if elapsed > LIMIT_S or peak_mib(proc) > LIMIT_MIB:
                    killed.append(f"killed by the guard after {elapsed:.1f} s")
                    os.kill(proc.pid, getattr(signal, "SIGKILL", signal.SIGTERM))
                    return

        watcher = threading.Thread(target=guard, daemon=True)
        watcher.start()
        if os.name == "nt":
            code = proc.wait()
            peak = peak_mib(proc)
        else:
            _, status, usage = os.wait4(proc.pid, 0)
            proc.returncode = code = os.waitstatus_to_exitcode(status)
            peak = usage.ru_maxrss / (1024 ** 2 if sys.platform == "darwin" else 1024)
        wall = (time.perf_counter() - start) * 1000
        done.set()
        watcher.join()
        out.seek(0)
        err.seek(0)
        return Result(code, out.read(), err.read(), wall, peak, killed[0] if killed else "")


def normal(r, project):
    out, err = r.stdout, r.stderr
    for place, token in [(str(project), "<project>"), *PLACES]:
        out, err = out.replace(place.encode(), token.encode()), err.replace(place.encode(), token.encode())
    return r._replace(stdout=out, stderr=err)


def scans(key, args, cwd, json, interrupt=None, env=None):
    """Runs `launchkit __scan` and returns it with the reference result:
    the reference engine's live run, or the recorded one."""
    suite = "repos" if key.startswith("repo-") else "scan"
    if golden.MODE == "live":
        go = normal(run([*ENGINES["go"], *args], cwd, interrupt, env), cwd)
    rust = normal(run([*ENGINES["rust"], *args], cwd, interrupt, env), cwd)
    if golden.MODE == "record":
        golden.put(suite, key, golden.encode({"exit": rust.code, "stdout": outcome(rust, json)[1], "stderr": rust.stderr}))
        go = rust
    elif golden.MODE == "golden":
        rec = golden.get(suite, key)
        go = (Result(rec["exit"], *map(golden.raw, (rec["stdout"], rec["stderr"])), 0, 0, "")
              if rec else Result(0, b"", b"", 0, 0, "no recorded output"))
    return {"go": go, "rust": rust}


def problem(r, json, allowed):
    if r.killed:
        return r.killed
    if r.wall_ms > LIMIT_S * 1000 or r.peak_mib > LIMIT_MIB:
        return f"{r.wall_ms:.0f} ms and {r.peak_mib:.0f} MiB, over the {LIMIT_S} s or {LIMIT_MIB} MiB limit"
    if r.code not in allowed:
        return f"unexpected exit {r.code}"
    if r.code in REPORTED and not r.stdout.strip():
        return f"exit {r.code} without a report"
    if r.code in REPORTED and json:
        try:
            if not isinstance(report(r), dict):
                return "the JSON report is not an object"
        except ValueError as e:
            return f"invalid JSON report: {e}"
    return None


def reject_constant(name):
    raise ValueError(f"{name} is not JSON")


def report(r):
    return loads(r.stdout, parse_constant=reject_constant)


def outcome(r, json):
    if not json or r.code not in REPORTED:
        return r.code, r.stdout, r.stderr
    try:
        doc = report(r)
        dropped = [doc.pop(key) for key in ("engine_revision", "cli_version") if key in doc]
    except (ValueError, AttributeError):
        doc, dropped = None, []
    stripped, n = METADATA.subn(b"", r.stdout)
    return r.code, stripped if n == len(dropped) else r.stdout, r.stderr, dumps(doc)


def compare(name, path, only, usage=(), env=None, narrowed=False):
    same = True
    for mode, extra in (("json", ["--ci", "--format", "json"]), ("human", []), ("verbose", ["--verbose"])):
        json = mode == "json"
        results = scans(f"{REPO_KEYS.get(name, name)}/{mode}", ["--only", only, *extra, "."], path, json, env=env)
        unmatched = narrowed and all(r.code == 64 and NO_MATCH in r.stderr for r in results.values())
        allowed = REPORTED | ({64} if mode.replace("verbose", "human") in usage or unmatched else set())
        problems = {e: problem(r, json, allowed) for e, r in results.items()}
        go, rust = (outcome(results[e], json) for e in ENGINES)
        if go != rust or any(problems.values()):
            same = False
            print(f"   {name} {mode}: {SHOWN['go']} exit {go[0]}, rust exit {rust[0]}")
            for e, why in problems.items():
                if why:
                    print(f"     {SHOWN[e]}: {why}")
            for label, g, r in (("stdout", go[1], rust[1]), ("stderr", go[2], rust[2])):
                if g != r:
                    print(f"     {label} {SHOWN['go']}: {g[:400]!r}\n     {label} rust: {r[:400]!r}")
    print(f"{name:40} {'identical' if same else 'DIFF'}", flush=True)
    return same


def human_lines(want):
    """The lines the human report must hold for a labeled result: its row,
    then its message and suggestions unless it passed."""
    if want.get("skipped"):
        return ["Skipped: 1 (not verified)"]
    row = f"{want['title']}              {'✓ OK' if want['passed'] else '⚠ WARN'}"
    return [row] if want["passed"] else [row, f"└─ {want['message']}", *(f"• {s}" for s in want.get("suggestions", []))]


def labeled(name, path, only, want, code):
    """Scans `path` with Rust alone and judges it against its label."""
    ok = True
    for mode, extra in (("json", ["--ci", "--format", "json"]), ("human", [])):
        r = run([*ENGINES["rust"], "--only", only, *extra, "."], path)
        why = problem(r, mode == "json", REPORTED) or (r.code != code and f"exit {r.code}, want {code}")
        why = why or (r.stderr and f"stderr {r.stderr[-80:]!r}")
        if not why and mode == "json" and report(r)["checks"] != [want]:
            why = f"checks {report(r)['checks']}, want {[want]}"
        if not why and mode == "human":
            text = r.stdout.decode(errors="replace")
            why = next((f"no line {line!r}" for line in human_lines(want) if line not in text), None)
        if why:
            ok = False
            print(f"   {name} {mode}: {why}")
    print(f"{name:40} {'identical' if ok else 'DIFF'} (labeled)", flush=True)
    return ok


def cancel(path, only, after, env=None):
    results = scans(f"cancel-{path.name}", ["--only", only, "--ci", "--format", "json", "."], path, True, after, env)
    ok = True
    for e, r in results.items():
        why = problem(r, True, {130}) or ("" if (r.stdout, r.stderr) == (b"", CANCELLED) else "not the cancel transcript")
        ok &= not why
        print(f"   {SHOWN[e]}: exit {r.code} after {r.wall_ms:.0f} ms, stdout {r.stdout[:80]!r}, stderr {r.stderr[-80:]!r} {why}")
    print(f"{'cancel-' + path.name:40} {'identical' if ok else 'DIFF'}", flush=True)
    return ok


def perf(repos, only, runs):
    print(f"\nperf: {runs} runs each, --only {only}, median wall ms and peak RSS MiB")
    print(f"{'repository':24} {'go ms':>9} {'rust ms':>9} {'go MiB':>8} {'rust MiB':>8}")
    ok = True
    for name, path in repos.items():
        walls, peaks, outputs, problems = {"go": [], "rust": []}, {"go": [], "rust": []}, set(), []
        for i in range(runs):
            for e in ("go", "rust") if i % 2 == 0 else ("rust", "go"):
                r = run([*ENGINES[e], "--only", only, "--ci", "--format", "json", "."], path)
                why = problem(r, True, REPORTED)
                if why:
                    problems.append(f"   {e} run {i + 1}: {why}")
                outputs.add(outcome(r, True))
                walls[e].append(r.wall_ms)
                peaks[e].append(r.peak_mib)
        go_ms, rust_ms = median(walls["go"]), median(walls["rust"])
        go_mib, rust_mib = max(peaks["go"]), max(peaks["rust"])
        row_ok = not problems and len(outputs) == 1 and rust_ms <= go_ms and rust_mib <= go_mib
        ok &= row_ok
        print("\n".join(problems), end="\n" if problems else "")
        print(f"{name:24} {go_ms:9.1f} {rust_ms:9.1f} {go_mib:8.1f} {rust_mib:8.1f} {'ok' if row_ok else 'FAIL'}")
    return ok


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--skip-repos", action="store_true", help="leave out the pinned repositories")
    parser.add_argument("--repos-dir", type=Path, help="where the pinned repositories are fetched and kept")
    parser.add_argument("--runs", type=int, default=0, help="timed runs per engine on each pinned repository")
    parser.add_argument("--only", help="comma-separated IDs to run instead of every ported check and service")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--golden", action="store_true", help="compare `launchkit __scan` with the recorded output in tests/parity/golden")
    modes.add_argument("--record", action="store_true", help="record `launchkit __scan` output in tests/parity/golden")
    opts = parser.parse_args()
    if (opts.golden or opts.record) and (opts.only or opts.runs):
        parser.error("--golden and --record run every check once; leave out --only and --runs")
    golden.MODE = "golden" if opts.golden else "record" if opts.record else "live"
    rust_bin = ENGINES["rust"][0]
    with_repos = not opts.skip_repos and (opts.repos_dir is not None or golden.MODE == "live")
    if opts.record:
        stamp = golden.STAMP.read_text() if golden.STAMP.exists() else ""
        if stamp not in {golden.build_id(rust_bin, with_repos), golden.build_id(rust_bin, True)}:
            sys.exit(f"--record needs a live comparison that was identical on this build first: run.py{'' if with_repos else ' --skip-repos'}")
    if golden.MODE == "live":
        golden.STAMP.unlink(missing_ok=True)
        live_id = golden.build_id(rust_bin, with_repos)
    if opts.golden:
        SHOWN["go"] = "recorded"
    only = opts.only or ported()

    site = fixture_site.start()
    zone = fixture_zone.start()
    ENV["LAUNCHKIT_DNS_SERVER"] = zone.address
    with TemporaryDirectory() as temp:
        tmp = Path(temp).resolve()
        ports = [site.base, site.tls_base, site.dead_url, f"http://{zone.address}"]
        PLACES[:] = [(str(tmp), "<tmp>"), *((f"{host}:{url.rsplit(':', 1)[1]}", f"{host}:<{name}>")
                     for name, url in zip(("site", "tls", "dead", "zone"), ports) for host in ("127.0.0.1", "localhost"))]
        ENV["PATH"] = str(corpora.audit_bin(tmp / "audit-bin" / "default", corpora.CLEAN_AUDIT)) + os.pathsep + ENV.get("PATH", "")
        audits = corpora.build_vulnerability(tmp / "corpus", tmp / "audit-bin")
        envs = {name: {**ENV, "PATH": path} for name, (_, path) in audits.items()}
        found = {**corpora.build_parity(tmp / "corpus"), **corpora.build_generated(tmp / "corpus")}
        found.update({name: corpus for name, (corpus, _) in audits.items()})
        found.update(corpora.build_well_known(tmp / "corpus"))
        found.update(corpora.build_site(tmp / "corpus", site))
        found.update(corpora.build_network(tmp / "corpus", site))
        found.update(corpora.build_index_now_stripe(tmp / "corpus", site))
        found.update(corpora.build_pages(tmp / "corpus"))
        found.update(corpora.build_seo(tmp / "corpus", site))
        found.update(corpora.build_self(tmp, golden.MODE == "record"))
        mail, mail_labeled = corpora.build_email_auth(tmp / "corpus", site)
        found.update(mail)
        configs, usage = corpora.build_config(tmp / "config", golden.MODE != "live")
        found.update(configs)
        repos = corpora.build_repos((opts.repos_dir or tmp / "repos").resolve(), golden.MODE == "live") if with_repos else {}
        found.update(repos)
        results = [compare(name, path, only, usage.get(name, ()), envs.get(name), bool(opts.only)) for name, path in found.items()]
        for name, (path, want, code) in mail_labeled.items():
            want = loads(dumps(want).replace("{dns}", zone.address))
            results.append(labeled(name, path, "email_auth", want, code))
        results.append(cancel(corpora.build_slow(tmp), ported(), 1.0))
        results.append(cancel(corpora.build_slow_config(tmp), ported(), 0.1))
        if os.name != "nt":
            slow, slow_path = corpora.build_slow_audit(tmp, tmp / "audit-bin")
            results.append(cancel(slow, ported(), 1.0, {**ENV, "PATH": slow_path}))
        fast = perf(repos, only, opts.runs) if opts.runs and repos else True
    site.close()
    zone.close()
    results.extend(commands.run_all())
    print(f"identical: {sum(results)}/{len(results)}")
    ok = all(results) and fast and gen_services.is_current()
    if ok and golden.MODE == "record":
        golden.save()
    if ok and golden.MODE == "live" and not opts.only and golden.build_id(rust_bin, with_repos) == live_id:
        golden.STAMP.write_text(live_id)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
