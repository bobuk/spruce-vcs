#!/usr/bin/env python3
"""A `gh` for tests with one GitHub behind it that remembers: `$FAKE_GH_DIR/state.json`.

state.json   {"viewer": login, "default": "o/n", "page": 2, "next": 1000,
              "prs": {"o/n#7": <GitHub's object>}, "comments": {"o/n#7": [...]}, "commits": {"o/n#7": [...]},
              "faults": [{"on": "POST */comments", "when": "before" | "after", "times": 1, "say": "..."}],
              "hold": "POST */comments"}
requests.log one line for each request, `METHOD PATH`; writes have the body after it

A fault "before" fails the request, "after" does it and loses the answer; one that says "kill" kills the program that ran it. `hold` keeps requests waiting until there is a file `go`.
"""
import fcntl
import fnmatch
import json
import os
import signal
import sys
import time

ROOT = os.environ["FAKE_GH_DIR"]


def fail(text):
    if text == "kill":
        os.kill(os.getppid(), signal.SIGKILL)
    print(text, file=sys.stderr)
    sys.exit(1)


class State:
    def __enter__(self):
        self.lock = open(os.path.join(ROOT, "lock"), "w")
        fcntl.flock(self.lock, fcntl.LOCK_EX)
        with open(os.path.join(ROOT, "state.json")) as f:
            self.all = json.load(f)
        return self.all

    def __exit__(self, *_):
        path = os.path.join(ROOT, "state.json")
        with open(path + ".tmp", "w") as f:
            json.dump(self.all, f)
        os.replace(path + ".tmp", path)
        self.lock.close()


def log(line):
    with open(os.path.join(ROOT, "requests.log"), "a") as f:
        f.write(line.replace("\n", "~") + "\n")


def hold(request):
    """The barrier: a request that `hold` names stays here until the test lets it `go`."""
    with State() as s:
        held = s.get("hold")
    if held and fnmatch.fnmatch(request, held):
        end = time.time() + 30
        while not os.path.exists(os.path.join(ROOT, "go")) and time.time() < end:
            time.sleep(0.01)


def fault(request, when):
    with State() as s:
        for f in s.get("faults", []):
            if f["when"] == when and f["times"] > 0 and fnmatch.fnmatch(request, f["on"]):
                f["times"] -= 1
                return f["say"]
    return None


def answer(s, method, path, fields):
    path, _, query = path.partition("?")
    part = path.split("/")
    if part[0] != "repos":
        fail("gh: Not Found (HTTP 404)")
    repo, rest = "/".join(part[1:3]), part[3:]
    if rest[0] == "pulls" and len(rest) == 2:
        pr = s["prs"].get(f"{repo}#{rest[1]}") or fail("gh: Not Found (HTTP 404)")
        if method == "PATCH":
            pr.update(fields)
        return pr
    if rest[0] == "issues" and rest[1] == "comments":
        for list_ in s["comments"].values():
            for c in list_:
                if c["id"] == int(rest[2]):
                    if method == "PATCH":
                        c.update(fields)
                    return c
        fail("gh: Not Found (HTTP 404)")
    if rest[0] in ("issues", "pulls") and len(rest) == 3:
        key = f"{repo}#{rest[1]}"
        if rest[0] == "issues" and rest[2] == "comments":
            list_ = s["comments"].setdefault(key, [])
            if method == "POST":
                s["next"] += 1
                c = {"id": s["next"], "user": {"login": s["viewer"], "id": 1}, "body": fields["body"],
                     "created_at": "2026-12-05T10:00:00Z", "updated_at": "2026-12-05T10:00:00Z",
                     "html_url": f"https://github.com/{repo}/pull/{rest[1]}#issuecomment-{s['next']}"}
                list_.append(c)
                return c
            return list_
        if rest[0] == "pulls" and rest[2] == "commits":
            return s["commits"].get(key, [])
        return []
    if rest[0] == "commits":
        return {"check_runs": [], "statuses": []}
    fail(f"fake gh: nothing at {path}")


def main():
    args = sys.argv[1:]
    if args[:2] == ["repo", "view"]:
        with State() as s:
            print(json.dumps({"nameWithOwner": s["default"], "url": f"https://github.com/{s['default']}",
                              "viewerPermission": "WRITE"}))
        return
    if args[:2] == ["pr", "create"]:
        with State() as s:
            print(f"https://github.com/{s['default']}/pull/{s['created']}")
        return
    if args[:1] != ["api"]:
        fail(f"fake gh: {args}")
    method, paginate, path, fields, args = "GET", False, None, {}, args[1:]
    while args:
        a = args.pop(0)
        if a == "-X":
            method = args.pop(0)
        elif a == "--paginate":
            paginate = True
        elif a in ("-f", "-F"):
            k, _, v = args.pop(0).partition("=")
            fields[k] = v
        elif a in ("--hostname", "-H"):
            args.pop(0)
        else:
            path = a
    if path == "graphql":
        request = "GRAPHQL " + ("viewer" if "viewer" in fields["query"] else "other")
    else:
        request = f"{method} {path}"
    log(request + ("" if method == "GET" or path == "graphql" else " " + json.dumps(fields, sort_keys=True)))
    hold(request)
    said = fault(request, "before")
    if said:
        fail(said)
    with State() as s:
        if path == "graphql":
            if "viewer" not in fields["query"]:
                fail("fake gh: no such query")
            out = {"data": {"viewer": {"login": s["viewer"]}}}
        else:
            out = answer(s, method, path, fields)
        out, page = json.loads(json.dumps(out)), s.get("page", 2)
    said = fault(request, "after")
    if said:
        fail(said)
    if isinstance(out, list):
        # one array for each page, as gh prints them; only the first without --paginate
        pages = [out[i:i + page] for i in range(0, len(out), page)] or [[]]
        print("".join(json.dumps(p) for p in (pages if paginate else pages[:1])))
    else:
        print(json.dumps(out))


main()
