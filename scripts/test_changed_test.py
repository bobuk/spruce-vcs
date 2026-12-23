#!/usr/bin/env python3
"""Tests of scripts/test_changed.py: small cargo workspaces in temporary folders, picked from with --dry-run.
Nothing is built and no Rust test runs; needs git and cargo.

    python3 scripts/test_changed_test.py
"""

import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "test_changed.py"
ENV = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
    ENV.pop(name, None)


def tests(*names):
    return "".join(f"#[test]\nfn {name}() {{}}\n\n" for name in names)


EACH = """macro_rules! each {
    ($($check:ident: $($agent:ident)*;)*) => { $(mod $check { $(
        #[test]
        fn $agent() {
            super::$check(stringify!($agent)); // a bracket in a comment: }
        }
    )* })* };
}

"""
CALL = """each! {
    first: codex pi;
    second: codex pi cursor;
}

"""
HELPER = "fn helper() -> u32 {\n    1\n}\n\n"
SHARED = """#[macro_export]
macro_rules! properties {
    ($list:ident: $($lang:ident $i:literal),*) => {$(
        mod $lang {
            fn on() {}
            #[test]
            fn additions() {}
            #[test]
            fn deletions() {}
        }
    )*};
}
"""


class Workspace(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.git("init", "-q", "-b", "main")

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, env=ENV, check=True)

    def write(self, path, text):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def package(self, name, *dependencies):
        lines = [f'{other} = {{ path = "../{other}" }}\n' for other in dependencies]
        self.write(f"crates/{name}/Cargo.toml",
                   f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\n{"".join(lines)}')
        self.write(f"crates/{name}/src/lib.rs", "")

    def commit(self):
        """What is written so far is the base of the change."""
        self.write("Cargo.toml", '[workspace]\nresolver = "2"\nmembers = ["crates/*"]\n')
        self.git("add", "-A")
        self.git("-c", "user.name=T", "-c", "user.email=t@localhost", "commit", "-q", "-m", "base")

    def output(self, *args, folder="."):
        run = subprocess.run([sys.executable, str(SCRIPT), "--dry-run", *args], cwd=self.root / folder, env=ENV,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout

    def picks(self, *args, folder="."):
        """(how many tests, of how many, program -> its tests in the order they were taken)."""
        text = self.output(*args, folder=folder)
        ran, total = re.match(r"(\d+) tests of (\d+) ", text).groups()
        programs = re.findall(r"^  (\S+) (?:--\w+ )?(\S+): (\d+)$", text, re.M)
        return int(ran), int(total), [(f"{package} {program}", int(count)) for package, program, count in programs]

    def test_dependents_are_candidates_too(self):
        self.package("low")
        self.write("crates/low/src/style.css", "a {}\n")
        self.write("crates/low/src/graph.rs", "")
        self.package("middle", "low")
        self.package("top", "middle")
        self.write("crates/top/tests/viewer.rs", tests("a_page"))
        self.package("aside")
        self.write("crates/aside/tests/other.rs", tests("not_near"))
        self.commit()
        for path in ("crates/low/src/style.css", "crates/low/src/graph.rs"):
            with self.subTest(path):
                self.write(path, "\n/* new */\n")
                self.assertEqual(self.picks("--part", "2"), (1, 2, [("top viewer", 1)]))
                self.git("checkout", "-q", ".")
        # with programs of its own: they come first, and the limit holds
        self.write("crates/low/tests/own.rs", tests("own"))
        self.write("crates/top/tests/graph.rs", tests("a_graph"))
        self.commit()
        self.write("crates/low/src/style.css", "b {}\n")
        self.assertEqual(self.picks("--part", "4"), (1, 4, [("low own", 1)]))
        self.write("crates/low/src/graph.rs", "\n")
        self.assertEqual(self.picks("--part", "4"), (1, 4, [("top graph", 1)]))

    def test_tests_made_by_a_macro(self):
        self.package("app")
        self.write("crates/app/tests/parity.rs", EACH + CALL + HELPER + tests("plain"))
        self.write("crates/app/tests/support/model.rs", SHARED + HELPER)
        self.write("crates/app/tests/seeded.rs", "properties!(LIST: java 0, kotlin 1);\n\n" + HELPER)
        self.write("crates/app/tests/many.rs", tests(*(f"t{i}" for i in range(10))))
        self.commit()
        # the helper after the macro is not a test: the file's own tests are taken, all 5 + 1 of 20
        self.write("crates/app/tests/parity.rs", EACH + CALL + HELPER.replace("1", "2") + tests("plain"))
        ran, total, programs = self.picks("--part", "3")
        self.assertEqual((ran, total, programs), (6, 20, [("app parity", 6)]))
        # over the limit: `codex` stands for two tests, and there is room for only one of `cursor` and `plain`
        self.assertEqual(self.picks("--part", "6"), (3, 20, [("app parity", 3)]))
        # a macro of another file
        self.write("crates/app/tests/seeded.rs", "properties!(LIST: java 0, kotlin 2);\n\n" + HELPER)
        self.git("checkout", "-q", "crates/app/tests/parity.rs")
        self.assertEqual(self.picks("--part", "5"), (4, 20, [("app seeded", 4)]))

    def test_the_names_exist(self):
        """What the runner is asked for: the names the macro makes, never the helper's."""
        self.package("app")
        self.write("crates/app/tests/parity.rs", EACH + CALL + HELPER + tests("plain"))
        self.commit()
        self.write("crates/app/tests/parity.rs", EACH + CALL + HELPER.replace("1", "2") + tests("plain"))
        # a stub `cargo` that answers `metadata` with the real one and writes down the rest
        tools = self.root / "target-tools"
        self.write("target-tools/cargo", '#!/bin/sh\n[ "$1" = metadata ] && PATH=$REAL_PATH && exec cargo "$@"\n'
                                         'echo "$@" >> "$ASKED"\n')
        (tools / "cargo").chmod(0o755)
        (tools / "cargo-nextest").symlink_to("cargo")
        asked = self.root / "asked"
        env = {**ENV, "PATH": f"{tools}{os.pathsep}{ENV['PATH']}", "REAL_PATH": ENV["PATH"], "ASKED": str(asked)}
        subprocess.run([sys.executable, str(SCRIPT), "--part", "2"], cwd=self.root, env=env, check=True,
                       stdout=subprocess.DEVNULL)
        self.assertIn("test(/(^|::)(codex|cursor)(::|$)/)", asked.read_text())

    def test_the_root_of_a_crate_has_its_tests_beside_it(self):
        self.package("app")
        self.write("crates/app/src/tests.rs", tests("one", "two", "three"))
        self.package("tool")
        (self.root / "crates/tool/src/lib.rs").unlink()
        self.write("crates/tool/src/main.rs", "fn main() {}\n")
        self.write("crates/tool/src/tests.rs", tests("four"))
        self.commit()
        self.write("crates/app/src/lib.rs", "#[cfg(test)]\nmod tests;\n")
        self.assertEqual(self.picks("--part", "2"), (2, 4, [("app --lib", 2)]))
        self.git("checkout", "-q", ".")
        self.write("crates/tool/src/main.rs", "fn main() {}\n#[cfg(test)]\nmod tests;\n")
        self.assertEqual(self.picks("--part", "2"), (1, 4, [("tool tool", 1)]))

    def test_the_folder_of_the_caller_does_not_matter(self):
        self.package("app")
        self.write("crates/app/src/part.rs", tests("inside"))
        self.write("crates/app/tests/whole.rs", tests("a", "b"))
        self.commit()
        self.write("crates/app/src/part.rs", tests("inside") + "// new\n")
        self.write("crates/app/tests/fresh.rs", tests("untracked"))
        expected = self.output("--part", "2")
        self.assertRegex(expected, r"app --test fresh: 1\n")
        self.assertRegex(expected, r"^2 tests of 4 ")
        self.assertEqual(self.output("--part", "2", folder="crates/app"), expected)


if __name__ == "__main__":
    unittest.main()
