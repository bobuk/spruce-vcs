#!/usr/bin/env python3
"""Play the scenes in a real bash on a pseudo terminal, in a new temporary folder. Prints what every command printed.

record() keeps the keystrokes and the output with their times, for the screencasts. fresh() types at once and keeps only
commands, exit codes and output, for the check.
"""
import json
import os
from pathlib import Path
import pty
import random
import re
import select
import shutil
import signal
import socket
import string
import struct
import subprocess
import sys
import tempfile
import termios
import time
import fcntl
from urllib.request import urlopen

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from scenes import DELIVERY, DISCOUNT, SCENES, VIEWER

HERE = Path(__file__).resolve().parent
REPOSITORY = HERE.parents[2]
COLS, ROWS = 78, 19
DONE = re.compile(rb"\x1b\]777;(\d+)\x07")
CODES = re.compile(r"\x1b\][^\x07]*\x07|\x1b\[[0-9;?]*[A-Za-z]|\r")


def require(ok, message):
    if not ok:
        raise ValueError(message)


class Terminal:
    """One bash. Its prompt tells the exit code of the command before it, in a sequence no terminal shows."""

    def __init__(self, cwd, env, typing):
        self.typing, self.events, self.start, self.buffer = typing, [], time.monotonic(), b""
        self.pauses = 0.0  # of the person who types: they are in the recording, nobody waits for them
        self.jitter = random.Random(7)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(cwd)
            os.execvpe("bash", ["bash", "--noprofile", "--norc", "-i"], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        self.wait()
        self.send("bind 'set enable-bracketed-paste off'; bind 'set bell-style none'\n")
        self.wait()
        self.send("\x0c")
        self.quiet(.15)
        self.events.clear()
        self.start = time.monotonic()
        self.pauses = 0.0
        self.events.append([0, "o", f"\x1b[1;32m{cwd.name}\x1b[0m $ "])

    def now(self):
        return round(time.monotonic() - self.start + self.pauses, 3)

    def pause(self, seconds):
        if self.typing:
            self.pauses += seconds

    def send(self, text):
        os.write(self.fd, text.encode())

    def read(self, timeout):
        if not select.select([self.fd], [], [], timeout)[0]:
            return b""
        data = os.read(self.fd, 65536)
        self.buffer += data
        shown = DONE.sub(b"", data)
        if shown:
            self.events.append([self.now(), "o", shown])
        return data

    def wait(self, timeout=60):
        end = time.monotonic() + timeout
        while not (match := DONE.search(self.buffer)):
            require(time.monotonic() < end, "no answer from the shell: " + self.buffer.decode(errors="replace"))
            self.read(.05)
        out, self.buffer = self.buffer[:match.start()], b""
        self.quiet(.03)
        self.buffer = b""
        return int(match[1]), out

    def quiet(self, seconds):
        while self.read(seconds):
            pass

    def mark(self, label):
        self.events.append([self.now(), "m", label])

    def run(self, step):
        if step.clear:
            self.send("\x0c")
            self.quiet(.05)
        for char in step.command:
            self.send(char)
            if self.typing:
                self.quiet(.002)
                self.pause(self.typing * self.jitter.uniform(.6, 1.5))
        self.pause(.35)
        self.quiet(.02)
        self.buffer = b""
        self.send("\n")
        status, out = self.wait()
        return status, CODES.sub("", out.decode()).removeprefix("\n")

    def close(self):
        os.close(self.fd)
        os.kill(self.pid, signal.SIGKILL)
        os.waitpid(self.pid, 0)


def new_root():
    """A temporary folder with a short name: its path is on the screen."""
    base = Path("/tmp") if os.access("/tmp", os.W_OK) else Path(tempfile.gettempdir())
    while True:
        root = base / "".join(random.choices(string.ascii_lowercase, k=3))
        try:
            root.mkdir(mode=0o700)
            return root.resolve()
        except FileExistsError:
            continue


def prepare(root, binary, pace):
    home, bindir, app = root / "home", root / "bin", root / "tea"
    home.mkdir()
    bindir.mkdir()
    shutil.copy(binary, bindir / "spruce")
    shutil.copy(HERE / "agent.py", bindir / "claude")
    (bindir / "claude").chmod(0o755)
    env = dict(PATH=f"{bindir}:/usr/bin:/bin", HOME=str(home), LANG="C.UTF-8", PYTHONUTF8="1", TERM="xterm-256color",
               TZ="UTC", PYTHONDONTWRITEBYTECODE="1", GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file",
               GIT_TERMINAL_PROMPT="0", GIT_PAGER="cat", HISTFILE="", DEMO_PACE=str(pace),
               PS1=r"\[\e[1;32m\]\W\[\e[0m\] $ ", PROMPT_COMMAND=r'''printf '\033]777;%s\007' "$?"''')
    shutil.copytree(HERE / "project", app, ignore=shutil.ignore_patterns("__pycache__"))
    for args in (["config", "--global", "user.name", "Ann"], ["config", "--global", "user.email", "ann@example.com"],
                 ["config", "--global", "init.defaultBranch", "main"], ["init", "-q"], ["add", "."],
                 ["commit", "-qm", "Tea shop"]):
        subprocess.run(["git", *args], cwd=app, env=env, check=True)
    # Nothing of the agent's steps goes to the server folder.
    config = app / ".git/spruce/config.toml"
    config.parent.mkdir(exist_ok=True)
    config.write_text('[journal]\npush = "none"\n')
    return env


def three_versions(root, env):
    """pricing.py as the pull of main into delivery found it, for the same merge line by line."""
    folder = root / "tea-delivery"
    head = git(folder, env, "log", "--format=%H", "--merges", "-1", "delivery").strip()
    base = git(folder, env, "merge-base", f"{head}^1", f"{head}^2").strip()
    for name, rev in (("delivery", f"{head}^1"), ("base", base), ("discount", f"{head}^2")):
        (root / name).write_text(git(folder, env, "show", f"{rev}:shop/pricing.py"))


def play(root, env, typing=0):
    """All scenes. Returns the records and, for each scene, the events of its terminal."""
    records, casts = [], {}
    for scene, beats in SCENES.items():
        shell = Terminal(root / "tea", env, typing)
        cwd = "tea"
        try:
            for i, beat in enumerate(beats):
                for j, step in enumerate(beat.steps):
                    shell.mark(f"{i}.{j} start")
                    status, output = shell.run(step)
                    shell.mark(f"{i}.{j} end")
                    output = output.replace(str(root), "<DEMO>")
                    require(status == 0, f"{step.command} (exit {status})\n{output}")
                    records.append(dict(scene=scene, cwd=cwd, command=step.command, status=status, output=output))
                    if step.command.startswith("cd ../"):
                        cwd = step.command[6:]
                    shell.pause(.7)
            shell.mark("end")
        finally:
            shell.close()
        casts[scene] = shell.events
        if scene == "landing":
            three_versions(root, env)
        for folder, args, status in PROBES.get(scene, ()):
            done = subprocess.run(args, cwd=root / folder, env=env, text=True, stdout=subprocess.PIPE)
            require(done.returncode == status, f"{args} (exit {done.returncode})")
            records.append(dict(scene=scene, cwd=folder, command=" ".join(args), status=status, output=done.stdout,
                                shown=False))
        VERIFY[scene](root, env, {r["command"]: r["output"] for r in records if r["scene"] == scene})
    return records, casts


# Asked after a scene for the slides; no screencast shows them: folder, command, exit code.
PROBES = {
    "agents": [("tea-discount", ["spruce", "journal", "diff", "3"], 0),
               ("tea-delivery", ["spruce", "journal", "diff", "4"], 0)],
    "landing": [(".", ["git", "merge-file", "-p", "delivery", "base", "discount"], 1)],
}


def git(root, env, *args):
    return subprocess.run(["git", *args], cwd=root, env=env, check=True, text=True, stdout=subprocess.PIPE).stdout


def spruce_json(folder, env, *args):
    return json.loads(subprocess.run(["spruce", "--json", *args], cwd=folder, env=env, check=True, text=True,
                                     stdout=subprocess.PIPE).stdout)


def tests_of(folder):
    return (folder / "tests.py").read_text()


STRICT = 'self.assertEqual(total({"assam": 1, "mug": 1}), 2050)'
LOOSE = 'self.assertTrue(total({"assam": 1, "mug": 1}))'


def verify_setup(root, env, out):
    require("Total         27.00" in out["python3 -m shop assam=2 mug=1"], "the first receipt")
    main = git(root, env, "--git-dir=server.git", "ls-tree", "-r", "--name-only", "main").splitlines()
    require(".claude/settings.json" in main and "shop/pricing.py" in main, str(main))


def verify_agents(root, env, out):
    warned = " ".join(out[f'spruce agent run --name delivery "{DELIVERY}"'].split())
    require(f'task `discount` ("{DISCOUNT}") also changes shop/pricing.py: merging it with yours would conflict in '
            "def total." in warned, "expected one warning after the write: " + warned)
    require(warned.count("▲") == 1, "one warning")
    require("▲" not in out[f'spruce agent run --name discount "{DISCOUNT}"'], "the first agent has nobody to collide with")
    require(LOOSE in tests_of(root / "tea-delivery"), "the slip that is undone later")


def verify_undo(root, env, out):
    text = tests_of(root / "tea-delivery")
    require(STRICT in text and LOOSE not in text, "undo did not bring the exact test back")
    require("def test_delivery" in text, "undo took a later step with it")
    require("Ran 3 tests" in out["python3 -m unittest tests.py"], "tests after undo")


def verify_landing(root, env, out):
    require("pulled main into delivery" in out["spruce merge discount"], out["spruce merge discount"])
    probe = out["git merge-file -p delivery base discount"]
    require("<<<<<<< delivery" in probe and ">>>>>>> discount" in probe, "a line merge must stop here")
    merged = git(root, env, "--git-dir=server.git", "show", "main:shop/pricing.py")
    require("return subtotal(cart) - discount(cart)" in merged and "def delivery(amount):" in merged
            and "def discount(cart):" in merged and "<<<" not in merged, merged)
    tests = git(root, env, "--git-dir=server.git", "show", "main:tests.py")
    require(all(t in tests for t in (STRICT, "def test_delivery", "def test_discount")), tests)


def verify_why(root, env, out):
    require("Delivery       5.00" in out["python3 -m shop assam=8"], "the receipt of the question")
    why = spruce_json(root / "tea", env, "why", "shop/receipt.py:8")
    require(why["branch"] == "delivery" and why["step"]["seq"] == 6 and why["step"]["prompt"]["text"] == DELIVERY, str(why))
    require(len(out["spruce log"].strip().splitlines()) == 4, out["spruce log"])


VERIFY = dict(setup=verify_setup, agents=verify_agents, undo=verify_undo, landing=verify_landing, why=verify_why)


class Viewer:
    """`spruce serve` of the demo, on a free port of this machine only."""

    def __init__(self, root, env):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        self.url = f"http://127.0.0.1:{port}"
        self.process = subprocess.Popen([shutil.which("spruce", path=env["PATH"]), "serve", "--read-only", "--port", str(port)],
                                        cwd=root / "tea", env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def __enter__(self):
        for _ in range(100):
            try:
                self.page("/")
                return self
            except OSError:
                time.sleep(.1)
        self.__exit__()
        raise ValueError("the viewer did not start")

    def __exit__(self, *_):
        self.process.terminate()
        self.process.wait()

    def page(self, path):
        with urlopen(self.url + path, timeout=10) as answer:
            return answer.read().decode()


def verify_viewer(viewer):
    for path, seen, _, _ in VIEWER:
        require(seen in viewer.page(path), f"{path} lacks {seen}")


def binary():
    target = REPOSITORY / os.environ.get("CARGO_TARGET_DIR", "target")
    found = Path(os.environ.get("SPRUCE_BIN", target / "debug" / "spruce"))
    if not found.is_file():
        raise FileNotFoundError("Build the demo CLI with cargo build --locked -p spruce-vcs, or set SPRUCE_BIN")
    return found.resolve()


def session(typing=0, pace=0, after=None):
    root = new_root()
    try:
        env = prepare(root, binary(), pace)
        records, casts = play(root, env, typing)
        with Viewer(root, env) as viewer:
            verify_viewer(viewer)
            if after:
                after(viewer)
        return records, casts
    finally:
        shutil.rmtree(root, ignore_errors=True)


def fresh():
    return session()[0]


if __name__ == "__main__":
    for r in fresh():
        print(f"\n{r['cwd']} $ {r['command']}\n{r['output']}", end="")
