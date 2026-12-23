"""Results of checks from Python: `Repo.record_check`, `Repo.checks`, and what `Repo.merge` asks of them.

Run (from the repository root): crates/spruce-vcs-py/run-tests.sh crates/spruce-vcs-py/tests/test_task_checks.py
"""

import ast
import inspect
import json
import os
import subprocess
from pathlib import Path

import pytest

import spruce

SPRUCE = os.environ.get("SPRUCE_BIN", "spruce")
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "Py Test",
    "GIT_AUTHOR_EMAIL": "py@example.com",
    "GIT_COMMITTER_NAME": "Py Test",
    "GIT_COMMITTER_EMAIL": "py@example.com",
}


def run(cwd, *args, program=SPRUCE):
    env = {**os.environ, **GIT_ENV}
    done = subprocess.run([program, *args], cwd=cwd, env=env, check=True, capture_output=True, text=True)
    return done.stdout.strip()


def refs(root):
    return run(root, "for-each-ref", "--format=%(refname) %(objectname)", program="git")


def reopen(root, config, safe=False):
    (Path(root) / ".git/spruce").mkdir(exist_ok=True)
    (Path(root) / ".git/spruce/config.toml").write_text(config)
    return spruce.Repo(root, name="Py Test", email="py@example.com", safe=safe)


@pytest.fixture(params=[False, True], ids=["plain", "safe"])
def repo(request, tmp_path, monkeypatch):
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    run(tmp_path, "init", "app", "--local-main")
    return reopen(tmp_path / "app", '[merge]\nrequired_checks = ["test", "lint"]\n', request.param)


def task(repo, name, on=None):
    """A branch with one commit, marked ready: that commit."""
    repo.start(f"Task {name}", name=name, on=on)
    (Path(repo.root) / f"{name}.txt").write_text("1\n")
    head = repo.commit()["commit"]
    repo.ready()
    return head


def refused(repo, **kw):
    before = refs(repo.root)
    with pytest.raises(spruce.SpruceError) as e:
        repo.merge(**kw)
    assert refs(repo.root) == before, "a refusal moves nothing"
    assert (e.value.kind, e.value.code) == ("merge_policy", 9)
    return [(b["kind"], b["branch"], b["checks"]) for b in e.value.data["blockers"]]


def test_the_record_is_the_cli_s(repo):
    head = task(repo, "t1")
    at, link = "2026-01-31T12:00:00Z", "https://me:pw@ci.example/7"
    c = repo.record_check("test", "failure", completed_at=at, link=link, output="boom")["check"]
    assert (c["task"], c["commit"], c["name"], c["outcome"], c["time"]) == ("t1", head, "test", "failure", at)
    assert (c["actor"], c["link"], c["output"], c["shared"]) == ("Py Test", "https://ci.example/7", "boom", False)
    args = ["test", "--outcome", "failure", "--completed-at", at, "--link", link, "--output", "boom"]
    cli = json.loads(run(repo.root, "--json", "check", "record", *args))["check"]
    del c["shared"], cli["shared"]
    same = {"id": None, "actor": None}
    assert {**c, **same} == {**cli, **same}
    assert repo.checks("t1") == [c, cli]
    assert repo.status()["checks"]["history"] == [cli, c]
    repo.record_check("test", "success", task="t1", commit=head)
    assert [x["outcome"] for x in repo.checks("t1")] == ["failure", "failure", "success"]


def test_errors(repo):
    task(repo, "t1")
    before = refs(repo.root)
    for kw, slug in (
        ({"name": "a\nb"}, "bad_check_name"),
        ({"task": "nope"}, "unknown_branch"),
        ({"commit": "0" * 39 + "1"}, "unknown_commit"),
        ({"link": "javascript:alert(1)"}, "bad_link"),
        ({"completed_at": "now"}, "bad_time"),
    ):
        with pytest.raises(spruce.SpruceError) as e:
            repo.record_check(**{"name": "test", "outcome": "success", **kw})
        assert (e.value.slug, e.value.code) == (slug, 2)
    with pytest.raises(ValueError):
        repo.record_check("test", "skipped")
    with pytest.raises(spruce.SpruceError):
        repo.checks("nope")
    assert refs(repo.root) == before


def test_a_landing_needs_each_of_them(repo):
    task(repo, "t1")
    for dry_run in (False, True):
        assert refused(repo, branch="t1", dry_run=dry_run) == [("missing_checks", "t1", ["test", "lint"])]
    repo.record_check("test", "success")
    repo.record_check("lint", "failure")
    assert refused(repo) == [("failed_checks", "t1", ["lint"])]
    repo.record_check("lint", "success")
    assert repo.merge("t1", dry_run=True)["mergeable"]
    # another commit: again from the start
    (Path(repo.root) / "t1.txt").write_text("2\n")
    repo.commit()
    repo.ready()
    assert refused(repo) == [("missing_checks", "t1", ["test", "lint"])]
    for name in ("test", "lint"):
        repo.record_check(name, "success")
    assert repo.merge()["merged"] == "t1"


def test_stack_and_override(repo):
    task(repo, "p")
    task(repo, "c", on="p")
    for name in ("test", "lint"):
        repo.record_check(name, "success", task="c", commit="c")
        repo.record_check(name, "success", task="c", commit="p")
    assert refused(repo, branch="c", stack=True) == [("missing_checks", "p", ["test", "lint"])]
    m = repo.merge("c", stack=True, override_reason="CI is down")
    assert m["merged"] == ["p", "c"]
    assert repo.branch("p")["policy_override"] == {"reason": "CI is down", "bypassed": ["missing_checks"]}
    assert "policy_override" not in repo.branch("c")


def test_nothing_is_required_by_default(repo):
    repo = reopen(repo.root, "")
    task(repo, "t1")
    repo.record_check("test", "failure")
    assert repo.merge("t1")["merged"] == "t1"


def test_custom_patterns(repo):
    repo = reopen(repo.root, '[journal]\nredact_patterns = ["corp-[0-9]+"]\n')
    task(repo, "t1")
    c = repo.record_check("test", "failure", link="https://ci.example/corp-12/7", output="at corp-12")["check"]
    assert "corp-12" not in json.dumps(c) + json.dumps(repo.checks("t1"))
    assert c["link"] == "https://ci.example/[REDACTED]/7" and c["output"] == "at [REDACTED]"
    assert "output" not in run(repo.root, "show", "refs/spruce/branches/t1:checks.toml", program="git")


def test_type_hints():
    stub = Path(__file__).parent.parent / "spruce.pyi"
    repo = next(n for n in ast.parse(stub.read_text()).body if isinstance(n, ast.ClassDef) and n.name == "Repo")
    for name in ("record_check", "checks"):
        f = next(n for n in repo.body if isinstance(n, ast.FunctionDef) and n.name == name)
        assert list(inspect.signature(getattr(spruce.Repo, name)).parameters) == [a.arg for a in f.args.args]
