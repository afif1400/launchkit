"""Answer `init`'s prompts through a terminal, one at a time.

Each engine runs `init` on a pseudo-terminal in its own copy of the same
project. Each answer is typed only once its prompt is on the screen, as
a person would. The transcripts (with each directory written as
<project>) and the written preflight.yml and .gitignore must match byte
for byte.

    python3 tests/parity/init_pty.py
"""
import os
from pathlib import Path
import select
import sys
from tempfile import TemporaryDirectory
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from commands import ENGINES, reference  # noqa: E402

LIMIT_S = 30
FILES = {
    "index.html": "<html><head></head></html>\n",
    "package.json": '{"devDependencies": {"tailwindcss": "^3"}, "dependencies": {"stripe": "^14"}}\n',
    ".env": "POSTHOG_KEY=x\n",
}
# Prompt -> answer, in the order init asks.
ANSWERS = [
    ("Project name [site]: ", "Shop Front"),
    ("Staging URL (optional): ", "staging.example.com"),
    ("Production URL (optional): ", "example.com"),
    ("Use PostHog? [Y/n]: ", "n"),
    ("Use Stripe? [Y/n]: ", ""),
    ("Choose [1]: ", ""),
    ("GPL)? [y/N]: ", "yes"),
    ("advertisements? [y/N]: ", ""),
    ("(SPF/DMARC)? [y/N]: ", "y"),
    ("(e.g. mail.example.com): ", "Mail.Example.com"),
    ("crediting the team? [y/N]: ", "n"),
    ("Create .gitignore with preflight.yml? [Y/n]: ", "y"),
]


def transcript(engine, root):
    project = root / engine / "site"
    project.mkdir(parents=True)
    (project / ".home").mkdir()
    for rel, body in FILES.items():
        (project / rel).write_text(body)
    pid, fd = os.forkpty()
    if pid == 0:
        os.chdir(project)
        env = {**os.environ, "HOME": str(project / ".home"), "NO_COLOR": "1", "PREFLIGHT_NO_UPDATE_CHECK": "1"}
        cmd = [*ENGINES[engine], "init"]
        os.execve(cmd[0], cmd, env)
    seen = b""
    pending = list(ANSWERS)
    deadline = time.monotonic() + LIMIT_S
    while time.monotonic() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.2)
        if ready:
            try:
                chunk = os.read(fd, 4096)
            except OSError:
                break
            if not chunk:
                break
            seen += chunk
        if pending and seen.endswith(pending[0][0].encode()):
            os.write(fd, pending.pop(0)[1].encode() + b"\n")
    os.close(fd)
    _, status = os.waitpid(pid, 0)
    text = seen.replace(b"\r\n", b"\n").replace(str(project).encode(), b"<project>")
    files = {name: (project / name).read_bytes() for name in ("preflight.yml", ".gitignore") if (project / name).exists()}
    return os.waitstatus_to_exitcode(status), not pending, text, files


def run_all():
    if os.name == "nt":
        print(f"{'pty-init':40} skipped, no pseudo-terminals on Windows")
        return []
    with TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        rust = transcript("rust", root)
        go = reference("pty-init", rust, lambda: transcript("go", root), ("exit", "done", "stdout", "files"))
    same = go == rust and go[1] and "preflight.yml" in go[3]
    if go is None:
        print("   pty-init: no recorded output")
    elif not same:
        print(f"   pty-init: reference {go[:2]}, rust {rust[:2]}")
        print(f"     go:   {go[2][-600:]!r}\n     rust: {rust[2][-600:]!r}")
        for name in sorted(set(go[3]) | set(rust[3])):
            if go[3].get(name) != rust[3].get(name):
                print(f"     {name} go:   {go[3].get(name)!r}\n     {name} rust: {rust[3].get(name)!r}")
    print(f"{'pty-init':40} {'identical' if same else 'DIFF'}", flush=True)
    return [same]


if __name__ == "__main__":
    results = run_all()
    sys.exit(0 if all(results) else 1)
