#!/usr/bin/env python3
"""Run the tests closest to a change: at most a part of all tests, a tenth by default.

    python3 scripts/test_changed.py              # changes since the merge base with main
    python3 scripts/test_changed.py --part 3     # a third at most; --part 1 runs every test
    python3 scripts/test_changed.py --dry-run    # show the picks, run nothing

It takes, until the part is full: the tests whose lines changed, the changed test files, the
unit tests of the changed modules, the test programs named like a changed file, and by chance
(the same ones for the same change) two others of the changed packages and two of the packages
that depend on them. Only the picked programs are built. The tests are counted from the source
text, also those a `macro_rules!` macro of the repository makes. CI runs every test. Python 3.9
or newer, no packages; uses cargo-nextest when it is there.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import zlib
from collections import Counter
from pathlib import Path

NEAR = 4  # programs named like a changed file, at most
CHANCE = 2  # programs by chance, of the changed packages and of those that depend on them
ATTRIBUTE = re.compile(r"\s*#\[(?:\w+::)*(test|rstest|case)\b")
FUNCTION = re.compile(r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)")
MACRO = re.compile(r"^[ \t]*macro_rules!\s*(\w+)\s*(?=[({\[])", re.M)
CALL = re.compile(r"^[ \t]*(?:\$?\w+::)*(\w+)!\s*(?=[({\[])", re.M)
TOKEN = re.compile(r"""(?P<comment>//[^\n]*|/\*.*?\*/)|b?r(?P<raw>\#*)".*?"(?P=raw)|b?"(?:\\.|[^"\\])*"
                       |b?'(?:\\[^']+|\\'|[^'\\])'|'\w+|\d\w*(?:\.\d\w*)?|\$?\w+|=>|\S""", re.S | re.X)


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


def bracket(text, at):
    """The tokens between the bracket at `at` and the one that closes it, and the place after that one."""
    found, depth = [], 0
    for token in TOKEN.finditer(text, at):
        if not token["comment"]:
            found.append(token[0])
            depth += (token[0] in "([{") - (token[0] in ")]}")
            if depth == 0:
                return found[1:-1], token.end()
    return found[1:], len(text)


def after(tokens, at):
    """The index after the token at `at`, or after its closing bracket when it opens one."""
    depth = 0
    for i in range(at, len(tokens)):
        depth += (tokens[i] in "([{") - (tokens[i] in ")]}")
        if depth <= 0:
            return i + 1
    return len(tokens)


def bind(pattern, call, at, names):
    """Match a macro's pattern with the tokens of a call from `at`: the index after them, or None.
    `names` gets the values of each `$name:kind`, in one list however deep the repetition is."""
    i = 0
    while i < len(pattern):
        if pattern[i] == "$":  # $( ... ) separator operator
            close = after(pattern, i + 1)
            inner, separator = pattern[i + 2:close - 1], None
            if pattern[close] not in "*+?":
                separator, close = pattern[close], close + 1
            i = close + 1
            while at < len(call):
                once = {}
                end = bind(inner, call, at, once)
                if end is None or end == at:
                    break
                at = end
                for name, values in once.items():
                    names.setdefault(name, []).extend(values)
                if pattern[close] == "?" or separator and call[at:at + 1] != [separator]:
                    break
                at += separator is not None
        elif at >= len(call):
            return None
        elif pattern[i].startswith("$") and pattern[i + 1:i + 2] == [":"]:
            kind, start = pattern[i + 2], at
            if kind == "ident" and not re.match(r"[^\W\d]", call[at]):
                return None
            if kind in ("ident", "literal", "lifetime", "tt", "block"):
                at = after(call, at + (kind == "literal" and call[at] == "-"))
            else:  # an expression, a type...: up to what may follow it
                while at < len(call) and call[at] not in (",", ";", "=>"):
                    at = after(call, at)
            names.setdefault(pattern[i], []).append("".join(call[start:at]))
            i += 3
        elif pattern[i] == call[at]:
            i, at = i + 1, at + 1
        else:
            return None
    return at


def test_names(body):
    """How the tests in the body of a macro are named: `$name`, a plain name, or the `$name` of the module around."""
    found, modules, is_test = [], [], False
    for i, token in enumerate(body):
        if token == "mod" and body[i + 2:i + 3] == ["{"]:
            modules.append((after(body, i + 2), body[i + 1]))
        elif token == "#":
            attribute = ATTRIBUTE.match("".join(body[i:after(body, i + 1)]))
            is_test = is_test or bool(attribute) and attribute[1] != "case"
        elif token == "fn" and is_test:
            around = [name for end, name in modules if end > i and name.startswith("$")]
            name = body[i + 1]
            found.append(around[-1] if around and not name.startswith("$") else name)
            is_test = False
    return found


def macros_in(text):
    """The macros of a source file that make tests: name -> its rules (pattern, names of the tests)."""
    found = {}
    for macro in MACRO.finditer(text):
        tokens, i, rules = bracket(text, macro.end())[0], 0, []
        while i < len(tokens):
            arrow = after(tokens, i)
            end = after(tokens, arrow + 1)
            rules.append((tokens[i + 1:arrow - 1], test_names(tokens[arrow + 2:end - 1])))
            i = end + (tokens[end:end + 1] == [";"])
        if any(names for _, names in rules):
            found[macro[1]] = rules
    return found


def made_by(rules, call):
    """The tests a call of a macro makes: name -> how many have it. A name may be that of their module."""
    for pattern, tests in rules:
        names = {}
        if bind(pattern, call, 0, names) == len(call):
            return Counter(name for test in tests for name in (names.get(test, []) if test[0] == "$" else [test]))
    return Counter()


def tests_in(text, macros):
    """The tests of a source file: (name, first line, last line, how many tests it stands for)."""
    found, starts, spans = [], [], []
    for macro in MACRO.finditer(text):
        spans.append((macro.start(), bracket(text, macro.end())[1]))
    for call in CALL.finditer(text):
        if call[1] in macros and not any(start <= call.start() < end for start, end in spans):
            tokens, end = bracket(text, call.end())
            spans.append((call.start(), end))
            first, last = (text.count("\n", 0, at) + 1 for at in spans[-1])
            found += [[name, first, last, count] for name, count in made_by(macros[call[1]], tokens).items()]
    for start, end in spans:  # what is left are the tests written out; the line numbers stay
        starts.append(text.count("\n", 0, start) + 1)
        text = text[:start] + re.sub(r"[^\n]", " ", text[start:end]) + text[end:]
    first, cases, is_test, plain = None, 0, False, []
    for number, line in enumerate(text.splitlines(), 1):
        attribute = ATTRIBUTE.match(line)
        if attribute:
            first = first or number
            is_test = is_test or attribute[1] != "case"
            cases += attribute[1] == "case"
        if is_test and FUNCTION.match(line):
            plain.append([FUNCTION.match(line)[1], first, 10**9, max(cases, 1)])
            starts.append(first)
            first, cases, is_test = None, 0, False
    for test in plain:  # up to the next test or macro
        test[2] = min((start - 1 for start in starts if start > test[1]), default=10**9)
    return sorted(found + plain, key=lambda test: test[1])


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
    """The test programs of the workspace with their tests, and package -> the packages that depend on it."""
    meta = json.loads(out("cargo", "metadata", "--format-version", "1", "--no-deps"))
    all_programs, users = [], {package["name"]: set() for package in meta["packages"]}
    for package in meta["packages"]:
        for dependency in package["dependencies"]:
            if dependency.get("path") and dependency["name"] in users:
                users[dependency["name"]].add(package["name"])
        for target in package["targets"]:
            kind = target["kind"][0]
            kind = "lib" if kind in ("lib", "rlib", "cdylib", "staticlib") else kind
            if kind in ("lib", "bin", "test") and target.get("test", True):
                source = Path(target["src_path"]).relative_to(root)
                all_programs.append(Program(package["name"], kind, target["name"], source))
    all_programs.sort(key=lambda p: (p.kind != "lib", p.package, p.name))
    paths = map(Path, out("git", "-c", "core.quotepath=off", "ls-files", "--cached", "--others", "--exclude-standard",
                          "*.rs").splitlines())
    texts = {path: path.read_text(errors="replace") for path in paths if path.is_file()}
    macros = {path: macros_in(text) for path, text in texts.items()}
    shared = {name: rules for of_file in macros.values() for name, rules in of_file.items()}
    for path, text in texts.items():
        tests = tests_in(text, {**shared, **macros[path]})
        owner = next((p for p in all_programs if p.source == path), None) or next(
            (p for p in all_programs if p.modules in path.parents), None)
        if tests and owner:
            owner.files[path] = tests
    return all_programs, users


def main():
    ask = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ask.add_argument("--base", default="main", help="the changes count from the merge base with it")
    ask.add_argument("--part", type=int, default=10, help="one of N of all tests at most; 1 runs every test")
    ask.add_argument("--dry-run", action="store_true")
    args = ask.parse_args()
    root = Path(out("git", "rev-parse", "--show-toplevel").strip())
    os.chdir(root)  # the paths of git and of the sources are from the root, wherever the caller is
    nextest = shutil.which("cargo-nextest") is not None
    if args.part <= 1:
        command = ["cargo", "nextest", "run", "--workspace"] if nextest else ["cargo", "test", "--workspace"]
        print("every test:", " ".join(command), flush=True)
        return 0 if args.dry_run else subprocess.run(command, cwd=root).returncode

    every, users = programs(root)
    changes = changed_lines(out("git", "merge-base", args.base, "HEAD").strip())
    total = sum(p.count() for p in every)
    room = max(total // args.part, 1)
    picks, left, taken = {}, 0, set()  # program -> its tests (name, how many)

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
            picks.setdefault(program, []).append((name, cases))

    for path, lines in changes.items():  # 1. the tests whose own lines changed
        for program in every:
            for test in program.files.get(Path(path), []):
                if test[3] <= room and any(test[1] <= n <= test[2] for n in lines):
                    taken.add((Path(path), test[0]))
                    room -= test[3]
                    picks.setdefault(program, []).append((test[0], test[3]))
    roots = {p.source for p in every if p.kind != "test"}
    for kind in ("test", "unit"):  # 2. the rest of the changed files, and beside them
        for path in map(Path, changes):
            for program in every:
                if (program.kind == "test") != (kind == "test"):
                    continue
                take(program, path)
                if kind == "unit" and program.modules in path.parents:
                    stem = path.parent if path.name == "mod.rs" else path.with_suffix("")
                    folder = path.parent if path in roots else stem  # where its `mod tests;` is
                    for beside in (folder / "tests.rs", stem.with_name(stem.name + "_tests.rs")):
                        take(program, beside)
    touched = {p.package for p in every for path in map(Path, changes)
               if (p.modules if p.kind != "test" else p.source.parent) in path.parents}
    whole = [p for p in every if p.kind == "test" and p.files and p not in picks]
    words = {Path(path).stem.split("_")[0] for path in changes if path.endswith(".rs")} - {"main", "lib", "mod", "tests"}
    if any(Path(p).name in ("Cargo.toml", "Cargo.lock") for p in changes):
        touched = {p.package for p in every}
    dependents, new = set(), touched
    while new:  # directly or through another package
        new = {user for package in new for user in users[package]} - touched - dependents
        dependents |= new
    groups = [[p for p in whole if p.package in packages] for packages in (touched, dependents)]
    near = [p for group in groups for p in group if p.name.split("_")[0] in words][:NEAR]
    seed = zlib.crc32("\n".join(sorted(changes)).encode())
    for group in groups:  # 4. by chance
        rest = [p for p in group if p not in near]
        for _ in range(min(CHANCE, len(rest))):
            near.append(rest.pop(seed % len(rest)))
            seed = seed // 7 + 11
    for program in near:
        for path in list(program.files):
            take(program, path)

    ran = sum(cases for tests in picks.values() for _, cases in tests)
    print(f"{ran} tests of {total} (at most one of {args.part}); close to the change but over it: {left}")
    for program, tests in picks.items():
        print(f"  {program.package} {' '.join(program.build())}: {sum(cases for _, cases in tests)}")
    sys.stdout.flush()
    if args.dry_run or not picks:
        return 0
    picks = {program: sorted({name for name, _ in tests}) for program, tests in picks.items()}
    if nextest:
        build = {(a, b) for p in picks for a, b in [("-p", p.package), (p.build() + [""])[:2]]}
        only = [f"(package(={p.package}) & {'kind(lib)' if p.kind == 'lib' else f'binary(={p.name})'}"
                f" & test(/(^|::)({'|'.join(names)})(::|$)/))" for p, names in picks.items()]
        command = ["cargo", "nextest", "run", "--no-tests", "pass", "--no-fail-fast"]
        command += [word for pair in sorted(build) for word in pair if word] + ["-E", " | ".join(only)]
        return subprocess.run(command, cwd=root).returncode
    code = 0
    for program, names in picks.items():
        command = ["cargo", "test", "-q", "-p", program.package, *program.build(), "--", *names]
        code = subprocess.run(command, cwd=root).returncode or code
    return code


if __name__ == "__main__":
    sys.exit(main())
