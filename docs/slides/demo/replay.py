"""Run only inside a newly allocated temporary directory. Stdout is the transcript."""
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
REPOSITORY = HERE.parents[2]
DOUBLE = "Rewrite the increment and add twice."
SQUARE = "Try subtraction in add_one."


def require(ok, message):
    if not ok:
        raise ValueError(message)


def replay(root, binary):
    home = root / "home"
    bindir = root / "bin"
    app = root / "sample"
    seed = root / "seed"
    for folder in (home, bindir, seed):
        folder.mkdir()
    shutil.copy(binary, bindir / "spruce")
    shutil.copy(HERE / "agent.py", bindir / "claude")
    (bindir / "claude").chmod(0o755)
    env = dict(PATH=f"{bindir}:/usr/bin:/bin", HOME=str(home), LC_ALL="C", NO_COLOR="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file", GIT_TERMINAL_PROMPT="0",
               GIT_AUTHOR_DATE="2025-01-01T12:00:00Z", GIT_COMMITTER_DATE="2025-01-01T12:00:00Z")
    records = []

    def run(scene, cwd, *args, status=0):
        proc = subprocess.run(args, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        output = proc.stdout.replace(str(root), "<DEMO>")
        require(proc.returncode == status, f"{args} (exit {proc.returncode})\n{output}")
        records.append(dict(scene=scene, cwd=cwd.name if cwd != root else ".", command=shlex.join(args),
                            status=status, output=output))
        return output

    for key, value in (("user.name", "Demo Guide"), ("user.email", "guide@example.invalid"),
                       ("init.defaultBranch", "main"), ("core.autocrlf", "false"), ("merge.conflictStyle", "diff3")):
        run("prepare", root, "git", "config", "--global", key, value)
    hashes = {"LICENSE.txt": "71e0bd649395f47e82b500dc6261ce4b8e8d03774727f583e09f5b947e75de97",
              "simple.py": "8d0c6032edb0ba3579f8457b4881c362721f121989033c729f65caa98962081d"}
    fixture = HERE / "fixture"
    require({p.name for p in fixture.iterdir()} == set(hashes), "unexpected fixture contents")
    for name, digest in hashes.items():
        require(hashlib.sha256((fixture / name).read_bytes()).hexdigest() == digest, "fixture revision: " + name)
    shutil.copytree(fixture, seed, dirs_exist_ok=True)
    run("prepare", seed, "git", "init", "-q", "-b", "main")
    run("prepare", seed, "git", "add", ".")
    run("prepare", seed, "git", "commit", "-qm", "Teaching fixture")
    run("prepare", root, "git", "clone", "-q", "--no-local", "seed", "sample")
    run("prepare", app, "git", "remote", "remove", "origin")
    config = app / ".git/spruce/config.toml"
    config.parent.mkdir(exist_ok=True)
    config.write_text('[journal]\npush = "none"\n[worktree]\nauto_pull = false\n')
    run("prepare", app, "spruce", "init", "--create-remote", "../server.git")
    run("prepare", app, "spruce", "start", "--name", "setup", "Install recording hooks")
    run("prepare", app, "spruce", "agent", "install", "claude")
    run("prepare", app, "spruce", "finish", "--desc", "Install recording hooks")
    run("prepare", app, "spruce", "merge", "setup")
    run("assign", app, "spruce", "agent", "run", "--name", "double", DOUBLE)
    warning = run("collision", app, "spruce", "agent", "run", "--name", "square", SQUARE)
    hooks = [json.loads(line)["hookSpecificOutput"] for line in warning.splitlines() if line.startswith("{")]
    require(len(hooks) == 1 and hooks[0]["hookEventName"] == "PostToolUse", "expected one post-write warning")
    context = hooks[0]["additionalContext"]
    require(f'task `double` ("{DOUBLE}") also changes simple.py: merging it with yours would conflict in def add_one.' in context, context)
    a, b = root / "sample-double", root / "sample-square"
    base = (seed / "simple.py").read_text()
    square = "\n\ndef square(number):\n    return number ** 2\n"
    twice = "\n\ndef twice(number):\n    return number * 2\n"
    require((b / "simple.py").read_text() == base + square, "revision must restore add_one")
    run("revise", b, "cat", "simple.py")
    probe = run("merge", root, "git", "merge-file", "-p", "--diff3", "sample-double/simple.py",
                "seed/simple.py", "sample-square/simple.py", status=1)
    require("<<<<<<<" in probe, probe)
    run("merge", a, "spruce", "finish", "--desc", DOUBLE)
    run("merge", app, "spruce", "merge", "double")
    pulled = json.loads(run("merge", b, "spruce", "--json", "pull"))
    require(pulled["structural"] == ["simple.py"] and pulled["conflicts"] == [], str(pulled))
    merged = (b / "simple.py").read_text()
    expected = base.replace("number + 1", "1 + number") + square + twice
    require(merged == expected, repr(merged))
    why = json.loads(run("why", a, "spruce", "--json", "why", "simple.py:5"))
    require(why["text"] == "def twice(number):" and why["step"]["seq"] == 3 and why["branch"] == "double" and why["step"]["prompt"]["text"] == DOUBLE, str(why))
    run("why", a, "spruce", "why", "simple.py:5")
    require((b / "scratch.txt").exists(), "missing scratch before undo")
    run("undo", b, "spruce", "undo", "--step", "5", "--session", "sample-square")
    require(not (b / "scratch.txt").exists() and (b / "simple.py").read_text() == expected, "undo affected later work")
    run("land", b, "spruce", "finish", "--desc", "Add square")
    run("land", app, "spruce", "merge", "square")
    final = run("land", root, "git", "--git-dir=server.git", "show", "main:simple.py")
    require(final == expected, "incorrect server contents")
    files = run("land", root, "git", "--git-dir=server.git", "ls-tree", "--name-only", "main")
    require(files.splitlines() == [".claude", ".gitattributes", "LICENSE.txt", "simple.py"], files)
    return records


def fresh():
    if "SPRUCE_BIN" in os.environ:
        binary = Path(os.environ["SPRUCE_BIN"])
    else:
        target = REPOSITORY / os.environ.get("CARGO_TARGET_DIR", "target")
        binary = target / "debug" / "spruce"
    if not binary.is_file():
        raise FileNotFoundError("Build the demo CLI with cargo build --locked -p spruce-vcs, or set SPRUCE_BIN")
    binary = binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="spruce-film-") as directory:
        return replay(Path(directory), binary)


if __name__ == "__main__":
    print(json.dumps(fresh(), indent=2))
