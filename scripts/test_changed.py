#!/usr/bin/env python3
"""Run the tests closest to a change: at most a part of all tests, a tenth by default.

    python3 scripts/test_changed.py              # changes since the merge base with main
    python3 scripts/test_changed.py --part 3     # a third at most; --part 1 runs every test
    python3 scripts/test_changed.py --dry-run    # show the picks, run nothing

It takes, until the part is full: the tests whose lines changed, the changed test files, the
unit tests of the changed modules, the test programs named like a changed file, and two others
by chance (the same ones for the same change). Only the picked programs are built. The tests
are counted from the source text. CI runs every test. Python 3.9 or newer, no packages; uses
cargo-nextest when it is there.
"""

import argparse
import json
import re
import shutil
import subprocess
import sys
import zlib
from pathlib import Path

NEAR = 4  # programs named like a changed file, at most
CHANCE = 2  # programs by chance
ATTRIBUTE = re.compile(r"\s*#\[(?:\w+::)*(test|rstest|case)\b")
FUNCTION = re.compile(r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)")


def out(*args):
    return subprocess.run(args, capture_output=True, text=True, check=True).stdout


def changed_lines(base):
    """Each changed file with the line numbers that are new in it (all of a new file)."""
    files, now = {}, None
    for line in out("git", "-c", "core.quotepath=off", "diff", "-U0", "--no-color", "--no-ext-diff",
                    "--src-prefix=a/", "--dst-prefix=b/", base).splitlines():
        if line.startswith("--- a/"):
            files.setdefault(line[6:], set())  # also a deleted or renamed file
        elif line.startswith("+++ "):
            now = files.setdefault(line[6:], set()) if line.startswith("+++ b/") else set()
        elif line.startswith("@@") and now is not None:
            start, _, count = re.search(r"\+(\d+)(,(\d+))?", line).groups()
            now.update(range(int(start), int(start) + int(count or 1)))
    for path in out("git", "-c", "core.quotepath=off", "ls-files", "--others", "--exclude-standard").splitlines():
        files[path] = set(range(1, 100_000))
    return files


def tests_in(text):
    """The tests of a source file: (name, first line, last line, how many cases)."""
    found, first, cases, is_test = [], None, 0, False
    for number, line in enumerate(text.splitlines(), 1):
        attribute = ATTRIBUTE.match(line)
        if attribute:
            first = first or number
            is_test = is_test or attribute[1] != "case"
            cases += attribute[1] == "case"
        elif is_test and FUNCTION.match(line):
            found.append([FUNCTION.match(line)[1], first, 10**9, max(cases, 1)])
            if len(found) > 1:
                found[-2][2] = first - 1
            first, cases, is_test = None, 0, False
    return found


class Program:
    """One test program: the library, a binary, or a file of tests/."""

    def __init__(self, package, kind, name, source):
        self.package, self.kind, self.name, self.source = package, kind, name, source
        self.modules = source.parent / name if kind == "test" and source.name != "main.rs" else source.parent
        self.files = {}  # path -> its tests

    def build(self):
        return ["--lib"] if self.kind == "lib" else [f"--{self.kind}", self.name]

    def count(self):
        return sum(t[3] for tests in self.files.values() for t in tests)


def programs(root):
    meta = json.loads(out("cargo", "metadata", "--format-version", "1", "--no-deps"))
    all_programs = []
    for package in meta["packages"]:
        for target in package["targets"]:
            kind = target["kind"][0]
            kind = "lib" if kind in ("lib", "rlib", "cdylib", "staticlib") else kind
            if kind in ("lib", "bin", "test") and target.get("test", True):
                source = Path(target["src_path"]).relative_to(root)
                all_programs.append(Program(package["name"], kind, target["name"], source))
    all_programs.sort(key=lambda p: (p.kind != "lib", p.package, p.name))
    for path in out("git", "ls-files", "--cached", "--others", "--exclude-standard", "*.rs").splitlines():
        path = Path(path)
        if not path.is_file():
            continue
        tests = tests_in(path.read_text(errors="replace"))
        owner = next((p for p in all_programs if p.source == path), None) or next(
            (p for p in all_programs if p.modules in path.parents), None)
        if tests and owner:
            owner.files[path] = tests
    return all_programs


def main():
    ask = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ask.add_argument("--base", default="main", help="the changes count from the merge base with it")
    ask.add_argument("--part", type=int, default=10, help="one of N of all tests at most; 1 runs every test")
    ask.add_argument("--dry-run", action="store_true")
    args = ask.parse_args()
    root = Path(out("git", "rev-parse", "--show-toplevel").strip())
    nextest = shutil.which("cargo-nextest") is not None
    if args.part <= 1:
        command = ["cargo", "nextest", "run", "--workspace"] if nextest else ["cargo", "test", "--workspace"]
        print("every test:", " ".join(command), flush=True)
        return 0 if args.dry_run else subprocess.run(command, cwd=root).returncode

    every = programs(root)
    changes = changed_lines(out("git", "merge-base", args.base, "HEAD").strip())
    total = sum(p.count() for p in every)
    room = max(total // args.part, 1)
    picks, left, taken = {}, 0, set()  # program -> the names of its tests

    def take(program, path):
        """The tests of one file, as many as there is room for."""
        nonlocal room, left
        for name, _, _, cases in program.files.get(path, []):
            if (path, name) in taken:
                continue
            if cases > room:
                left += cases
                continue
            taken.add((path, name))
            room -= cases
            picks.setdefault(program, []).append(name)

    for path, lines in changes.items():  # 1. the tests whose own lines changed
        for program in every:
            for test in program.files.get(Path(path), []):
                if test[3] <= room and any(test[1] <= n <= test[2] for n in lines):
                    taken.add((Path(path), test[0]))
                    room -= test[3]
                    picks.setdefault(program, []).append(test[0])
    for kind in ("test", "unit"):  # 2. the rest of the changed files, and beside them
        for path in map(Path, changes):
            for program in every:
                if (program.kind == "test") != (kind == "test"):
                    continue
                take(program, path)
                if kind == "unit" and program.modules in path.parents:
                    stem = path.parent if path.name == "mod.rs" else path.with_suffix("")
                    for beside in (stem / "tests.rs", stem.with_name(stem.name + "_tests.rs")):
                        take(program, beside)
    touched = {p.package for p in every for path in map(Path, changes)
               if (p.modules if p.kind != "test" else p.source.parent) in path.parents}
    whole = [p for p in every if p.kind == "test" and p.files and p not in picks]
    words = {Path(path).stem.split("_")[0] for path in changes if path.endswith(".rs")} - {"main", "lib", "mod", "tests"}
    near = [p for p in whole if p.package in touched and p.name.split("_")[0] in words][:NEAR]
    if any(Path(p).name in ("Cargo.toml", "Cargo.lock") for p in changes):
        touched = {p.package for p in every}
    rest = [p for p in whole if p.package in touched and p not in near]
    seed = zlib.crc32("\n".join(sorted(changes)).encode())
    for _ in range(min(CHANCE, len(rest))):  # 4. by chance
        near.append(rest.pop(seed % len(rest)))
        seed = seed // 7 + 11
    for program in near:
        for path in list(program.files):
            take(program, path)

    ran = sum(map(len, picks.values()))
    print(f"{ran} tests of {total} (at most one of {args.part}); close to the change but over it: {left}")
    for program, names in picks.items():
        print(f"  {program.package} {' '.join(program.build())}: {len(names)}")
    sys.stdout.flush()
    if args.dry_run or not picks:
        return 0
    if nextest:
        build = {(a, b) for p in picks for a, b in [("-p", p.package), (p.build() + [""])[:2]]}
        only = [f"(package(={p.package}) & {'kind(lib)' if p.kind == 'lib' else f'binary(={p.name})'}"
                f" & test(/(^|::)({'|'.join(sorted(set(names)))})(::|$)/))" for p, names in picks.items()]
        command = ["cargo", "nextest", "run", "--no-tests", "pass", "--no-fail-fast"]
        command += [word for pair in sorted(build) for word in pair if word] + ["-E", " | ".join(only)]
        return subprocess.run(command, cwd=root).returncode
    code = 0
    for program, names in picks.items():
        command = ["cargo", "test", "-q", "-p", program.package, *program.build(), "--", *sorted(set(names))]
        code = subprocess.run(command, cwd=root).returncode or code
    return code


if __name__ == "__main__":
    sys.exit(main())
