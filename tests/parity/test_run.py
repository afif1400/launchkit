import contextlib
import io
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).parent))
import corpora  # noqa: E402
import golden  # noqa: E402
import run  # noqa: E402

WRAPPER = r'''
import os, signal, subprocess, sys, time
mode, cmd = sys.argv[1], sys.argv[2:]
if mode == "crash":
    os._exit(-1073741819) if os.name == "nt" else os.kill(os.getpid(), signal.SIGKILL)
if mode == "panic":
    sys.stderr.write("panic: runtime error\n")
    sys.exit(2)
if mode == "hang":
    time.sleep(20)
if mode in ("cancel", "cancel-junk"):
    def stop(*_):
        sys.stderr.buffer.write(b"junk" * (mode == "cancel-junk") + b"\nScan cancelled.\n")
        sys.stderr.buffer.flush()
        os._exit(130)
    for name in ("SIGINT", "SIGBREAK"):
        if hasattr(signal, name):
            signal.signal(getattr(signal, name), stop)
    for _ in range(200):
        time.sleep(0.1)
    sys.exit(0)
p = subprocess.run(cmd, capture_output=True)
out, err, code = p.stdout, p.stderr, p.returncode
if mode == "json-byte":
    out = out.replace(b'"cli_version": ', b'"cli_version": !', 1)
if mode == "revision" and b'"engine_revision"' not in out:
    out = out.replace(b'{\n', b'{\n  "engine_revision": "0123abc",\n', 1)
if mode in ("nested-a", "nested-b", "nested-escaped"):
    value = {"nested-a": b"a", "nested-b": b"b", "nested-escaped": b"\\u0061"}[mode]
    out = out.replace(b'{\n', b'{\n  "nested": {\n  "cli_version": "' + value + b'",\n  "n": 1},\n', 1)
if mode == "nan":
    out = b'{"checks": NaN}\n' if "--ci" in cmd else out
if mode == "blank":
    out = out if "--ci" in cmd else b"\n"
if mode in ("usage", "usage-stray"):
    out, err, code = b'  "cli_version": "x",\n' * (mode == "usage-stray" and "--ci" in cmd), b"", 64
if mode == "exit":
    code = 1 if code == 0 else 0
if mode == "stderr":
    err += b"warning\n"
sys.stdout.buffer.write(out)
sys.stderr.buffer.write(err)
sys.exit(code)
'''

REAL = dict(run.ENGINES)


def check(label, want_same, call, go=None, rust=None, **limits):
    saved = run.LIMIT_S, run.LIMIT_MIB
    run.ENGINES = {e: [sys.executable, str(wrapper), mode, *REAL[e]] if mode else REAL[e]
                   for e, mode in (("go", go), ("rust", rust))}
    run.LIMIT_S, run.LIMIT_MIB = limits.get("seconds", run.LIMIT_S), limits.get("mib", run.LIMIT_MIB)
    log = io.StringIO()
    try:
        with contextlib.redirect_stdout(log):
            same = call()
    except Exception as e:
        same = f"raised {e!r}"
    finally:
        run.ENGINES, (run.LIMIT_S, run.LIMIT_MIB) = dict(REAL), saved
    if same is not want_same:
        failures.append(f"{label}: want {'identical' if want_same else 'DIFF'}, got {same}\n{log.getvalue()}")


failures = []
only = run.ported()
with TemporaryDirectory() as temp:
    tmp = Path(temp)
    wrapper = tmp / "wrapper.py"
    wrapper.write_text(WRAPPER)
    clean = corpora.build_parity(tmp / "corpus")["parity-clean"]

    def row():
        return run.compare("parity-clean", clean, only)

    def cancel():
        return run.cancel(clean, only, 0.5)

    check("real engines", True, row)
    check("a revision only Go reports", True, row, go="revision")
    check("corrupted JSON metadata byte", False, row, rust="json-byte")
    check("changed exit code", False, row, rust="exit")
    check("different stderr", False, row, rust="stderr")
    check("both killed by a signal", False, row, go="crash", rust="crash")
    check("both exit 2 without a report", False, row, go="panic", rust="panic")
    check("timeout", False, row, rust="hang", seconds=2)
    path, started = run.os.environ["PATH"], run.time.perf_counter()
    run.os.environ["PATH"] = ""
    try:
        check("timeout without ps on PATH", False, row, rust="hang", seconds=2)
    finally:
        run.os.environ["PATH"] = path
    if run.time.perf_counter() - started > 15:
        failures.append("timeout without ps on PATH: the deadline was not enforced")
    check("a cli_version inside a nested object", False, row, go="nested-a", rust="nested-b")
    check("an escaped nested cli_version", False, row, go="nested-a", rust="nested-escaped")
    check("NaN in both JSON reports", False, row, go="nan", rust="nan")
    check("blank human reports", False, row, go="blank", rust="blank")
    check("a metadata line on a usage error", False,
          lambda: run.compare("parity-clean", clean, only, usage=("json", "human")), go="usage", rust="usage-stray")
    check("over the RSS limit", False, row, mib=1)
    check("matching cancel transcripts", True, cancel, go="cancel", rust="cancel")
    check("cancel transcript with a stderr prefix", False, cancel, go="cancel", rust="cancel-junk")
    try:
        golden.MODE = "record"
        check("recording", True, row)
        golden.MODE = "golden"
        check("its own recording", True, row)
        recorded = golden.get("scan", "parity-clean/human")
        recorded["stdout"] = recorded["stdout"].replace("Project", "Projekt", 1)
        check("a recording with one byte changed", False, row)
        del golden.suite("scan")["parity-clean/human"]
        check("a case with no recording", False, row)
    finally:
        golden.MODE = "live"

print("\n".join(failures) or "fault injection ok")
sys.exit(1 if failures else 0)
