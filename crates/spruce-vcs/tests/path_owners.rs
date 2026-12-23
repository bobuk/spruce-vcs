//! Path owners (`.spruce/owners`) from the command line and the viewer: refused with exit 9 and what is missing, landed
//! once an owner approves, `status`, `verify`; and that help and the documents say what these tests see.

mod common;
use common::*;

const RULES: &str = "/pay/ ann@example.com\n";

/// A project with a remote, whose main has `rules` and `pay/a.txt`.
fn project(rules: &str) -> (Env, PathBuf) {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "rules", "Rules"]);
    write(&dir, "pay/a.txt", "1\n");
    write(&dir, ".spruce/owners", rules);
    env.ok(&dir, &["finish", "--desc", "Rules"]);
    env.ok(&dir, &["merge", "rules"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.always_fetch(&dir);
    (env, dir)
}

fn write(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A ready task that changes `file`; `on`: stacked.
fn task(env: &Env, dir: &Path, name: &str, on: Option<&str>, file: &str) {
    let mut args = vec!["start", "--name", name, "A task"];
    args.extend(on.iter().flat_map(|p| ["--on", *p]));
    env.ok(dir, &args);
    write(dir, file, &format!("{name}\n"));
    env.ok(dir, &["finish"]);
}

fn ann(env: &Env, dir: &Path, args: &[&str]) {
    by("Ann", env, dir, args);
}

/// `who`, with an address of their own.
fn by(who: &str, env: &Env, dir: &Path, args: &[&str]) {
    let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args);
    c.env("GIT_CONFIG_COUNT", "2").env("GIT_CONFIG_KEY_0", "user.name").env("GIT_CONFIG_VALUE_0", who);
    c.env("GIT_CONFIG_KEY_1", "user.email");
    c.env("GIT_CONFIG_VALUE_1", format!("{}@example.com", who.to_lowercase()));
    let out = c.output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Human output: exit code, stdout, stderr.
fn raw(env: &Env, dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args).output().unwrap();
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), s(&out.stdout), s(&out.stderr))
}

/// Every ref of the clone and the remote but the tracking ones.
fn refs(env: &Env, dir: &Path) -> Vec<String> {
    let of = |d: &Path| env.git(d, &["for-each-ref", "--format=%(refname) %(objectname)"]);
    let all = of(dir) + "\n--\n" + &of(&env.root.join("remote.git"));
    all.lines().filter(|l| !l.starts_with("refs/remotes/")).map(String::from).collect()
}

/// `args` end with exit 9 for exactly `want`, and no ref moved.
fn refused(env: &Env, dir: &Path, args: &[&str], want: &[&str]) -> Value {
    let before = refs(env, dir);
    let (code, v) = env.spruce(dir, args);
    assert_eq!((code, &v["error"]["kind"], &v["error"]["code"]), (9, &json!("merge_policy"), &json!(9)), "{v:#}");
    let kinds: Vec<&str> = v["blockers"].as_array().unwrap().iter().map(|b| b["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, want, "{v:#}");
    assert_eq!(refs(env, dir), before, "{args:?} moved something");
    v
}

const MISSING: &[&str] = &["missing_owner_approvals"];

#[test]
fn from_a_refusal_to_a_landing() {
    let (env, dir) = project("/pay/ Ann <ann@example.com> bob@example.com\n");
    task(&env, &dir, "t1", None, "pay/a.txt");
    env.ok(&dir, &["review", "t1", "--approve"]);
    let ways = [&["merge", "t1"][..], &["merge", "t1", "--dry-run"], &["merge", "t1", "--dry-run", "--offline"]];
    let more = [&["merge", "t1", "--override", "now"][..], &["merge", "t1", "--dry-run", "--override", "now"]];
    for args in ways.iter().chain(&more).chain(&[&["merge", "--stack", "t1"][..]]) {
        let v = refused(&env, &dir, args, MISSING);
        let want = json!({
            "satisfied": false,
            "error": null,
            "approve_with": "spruce review t1 --approve",
            "paths": [{
                "path": "pay/a.txt",
                "change": "modified",
                "rule": ".spruce/owners:1",
                "pattern": "/pay/",
                "owners": ["Ann <ann@example.com>", "bob@example.com"],
                "required_approvals": 1,
                "approved_by": [],
                "stale": [],
                "remaining": 1,
                "possible_approvers": ["Ann <ann@example.com>", "bob@example.com"],
                "satisfied": false
            }]
        });
        assert_eq!(v["blockers"][0]["path_owners"], want, "{args:?}");
        assert_eq!(v["recommended_next_commands"], json!(["spruce review t1 --approve   # by an owner"]));
        assert_eq!(env.ok(&dir, &["status"])["path_owners"], want);
    }
    let (code, _, err) = raw(&env, &dir, &["merge", "t1"]);
    assert_eq!(code, 9);
    for part in ["pay/a.txt (1 more from any of Ann <ann@example.com>, bob@example.com)", "spruce review t1 --approve"]
    {
        assert!(err.contains(part), "{part}: {err}");
    }
    assert!(!err.contains("override"), "{err}");

    ann(&env, &dir, &["review", "t1", "--approve"]);
    let dry = env.ok(&dir, &["merge", "t1", "--dry-run"]);
    let owned = &dry["path_owners"];
    assert_eq!(
        (&owned["satisfied"], &owned["paths"][0]["approved_by"]),
        (&json!(true), &json!(["Ann <ann@example.com>"]))
    );
    assert_eq!((&owned["paths"][0]["remaining"], &owned["paths"][0]["possible_approvers"]), (&json!(0), &json!([])));
    let (code, out, _) = raw(&env, &dir, &["merge", "t1", "--dry-run"]);
    assert_eq!(code, 0);
    assert!(out.contains("ok pay/a.txt: 1 of 1, approved by Ann <ann@example.com>"), "{out}");
    let v = env.ok(&dir, &["merge", "t1"]);
    assert_eq!((&v["path_owners"], &v["policy_override"]), (owned, &Value::Null), "{v:#}");
    let shown = env.ok(&dir, &["branch", "show", "t1"]);
    assert_eq!(shown["landed_review"], env.ok(&dir, &["log", "-n", "1"])["commits"][0]["review"]);
    assert!(shown["landed_review"].is_string(), "{shown:#}");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

/// The lines of `text` about path owners, without their indent.
fn told(text: &str) -> Vec<&str> {
    let lines = text.lines().map(str::trim_start);
    lines.filter(|l| ["path owners: ", "!  ", "ok ", "p:", "c:"].iter().any(|p| l.starts_with(p))).collect()
}

#[test]
fn a_refusal_shows_all_approvals_as_status_and_the_page_do() {
    let (env, dir) =
        project("/pay/ ann@example.com bob@example.com cid@example.com approvals=2\n/pay/ok ann@example.com\n");
    env.ok(&dir, &["start", "--name", "t1", "A task"]);
    write(&dir, "pay/a.txt", "2\n");
    write(&dir, "pay/ok", "2\n");
    env.ok(&dir, &["finish"]);
    ann(&env, &dir, &["review", "t1", "--approve"]);
    let old = env.ok(&dir, &["status"])["head"].as_str().unwrap().to_string();
    write(&dir, "pay/a.txt", "3\n");
    env.ok(&dir, &["finish"]);
    by("Bob", &env, &dir, &["review", "t1", "--approve"]);

    let a = format!(
        "!  pay/a.txt: 1 of 2, approved by Bob <bob@example.com>, 1 more from any of ann@example.com, cid@example.com; \
         the approval of Ann <ann@example.com> at {} is for another version of it; \
         owners: ann@example.com, bob@example.com, cid@example.com (.spruce/owners:1 /pay/)",
        &old[..10]
    );
    let ok = "ok pay/ok: 1 of 1, approved by Ann <ann@example.com>; owners: ann@example.com (.spruce/owners:2 /pay/ok)";
    let want = ["path owners: 1 of 2 protected file(s) approved", &a, ok];
    let (_, out, _) = raw(&env, &dir, &["status"]);
    assert_eq!(told(&out), want, "{out}");
    let data = env.ok(&dir, &["status"])["path_owners"].clone();
    for args in [
        &["merge", "t1"][..],
        &["merge", "t1", "--dry-run"],
        &["merge", "t1", "--override", "now"],
        &["merge", "--stack", "t1"],
        &["--safe", "merge", "t1"],
    ] {
        let (code, out, err) = raw(&env, &dir, args);
        assert_eq!((code, out.as_str()), (9, ""), "{args:?}: {err}");
        assert_eq!(told(&err), want, "{args:?}: {err}");
        assert_eq!(err.matches("spruce review t1 --approve").count(), 1, "{err}");
        assert!(!err.contains("override"), "{err}");
        // the JSON is as it was: one line of message, the files in the blocker
        let v = refused(&env, &dir, args, MISSING);
        assert_eq!(v["blockers"][0]["path_owners"], data, "{args:?}");
        assert!(!v["error"]["message"].as_str().unwrap().contains('\n'), "{v:#}");
    }
    let (_, _, err) = raw(&env, &dir, &["--color", "always", "merge", "t1"]);
    assert!(err.contains("path owners: 1 of 2") && err.contains("\x1b["), "{err}");

    let page = env.viewer(&dir, false).get("/branch/t1").1;
    for part in [
        "data-owned=\"pay/a.txt\" data-satisfied=\"false\"",
        "1 of 2 approval(s) · owners: ann@example.com, bob@example.com, cid@example.com",
        "Approved by Bob &lt;bob@example.com&gt;",
        "Needs 1 more from any of ann@example.com, cid@example.com",
        "Not counted: the approval of Ann &lt;ann@example.com&gt;",
        "data-owned=\"pay/ok\" data-satisfied=\"true\"",
        "An owner approves with <code>spruce review t1 --approve</code>",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }

    by("Cid", &env, &dir, &["review", "t1", "--approve"]);
    let (code, out, _) = raw(&env, &dir, &["merge", "t1", "--dry-run"]);
    assert_eq!((code, told(&out)[0]), (0, "path owners: 2 of 2 protected file(s) approved"), "{out}");
}

#[test]
fn a_refusal_shows_the_approval_of_another_merge_result() {
    let (env, dir) = project(RULES);
    let text = |first: &str, last: &str| format!("{first}\n2\n3\n4\n5\n6\n7\n{last}\n");
    env.ok(&dir, &["start", "--name", "long", "Long"]);
    write(&dir, "pay/a.txt", &text("1", "8"));
    env.ok(&dir, &["finish"]);
    ann(&env, &dir, &["review", "long", "--approve"]);
    env.ok(&dir, &["merge", "long"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "t1", "A task"]);
    write(&dir, "pay/a.txt", &text("one", "8"));
    env.ok(&dir, &["finish"]);
    ann(&env, &dir, &["review", "t1", "--approve"]);
    env.ok(&dir, &["merge", "t1", "--dry-run"]);
    // main moves: what lands is the result of a merge Ann has not seen
    let out = env.root.join("outside");
    env.git(&env.root, &["clone", "-q", "remote.git", "outside"]);
    write(&out, "pay/a.txt", &text("1", "eight"));
    env.git(&out, &["commit", "-q", "-a", "-m", "around spruce"]);
    env.git(&out, &["push", "-q", "origin", "HEAD:main"]);
    let (code, _, err) = raw(&env, &dir, &["merge", "t1"]);
    assert_eq!(code, 9, "{err}");
    let lines = told(&err);
    assert_eq!(lines[0], "path owners: 0 of 1 protected file(s) approved", "{err}");
    assert!(lines[1].starts_with("!  pay/a.txt: 0 of 1, 1 more from ann@example.com; the approval of Ann"), "{err}");
    assert!(lines[1].contains("is for another version of it"), "{err}");
}

#[test]
fn a_refused_stack_names_the_branch_of_each_file() {
    let (env, dir) = project(RULES);
    task(&env, &dir, "p", None, "pay/p.txt");
    task(&env, &dir, "c", Some("p"), "pay/c.txt");
    let (code, _, err) = raw(&env, &dir, &["merge", "--stack", "c"]);
    assert_eq!(code, 9, "{err}");
    let of = |name: &str| format!("!  pay/{name}.txt: 0 of 1, 1 more from ann@example.com (.spruce/owners:1 /pay/)");
    let head = "path owners: 0 of 1 protected file(s) approved";
    assert_eq!(told(&err), ["p:", head, &of("p"), "c:", head, &of("c")], "{err}");
}

#[test]
fn status_says_it_before_ready_and_what_went_stale() {
    let (env, dir) = project(RULES);
    env.ok(&dir, &["start", "--name", "t1", "A task"]);
    write(&dir, "pay/a.txt", "2\n");
    env.ok(&dir, &["commit", "--push"]);
    let v = env.ok(&dir, &["status"]);
    assert_eq!((&v["ready"], &v["path_owners"]["paths"][0]["remaining"]), (&json!(false), &json!(1)), "{v:#}");
    ann(&env, &dir, &["review", "t1", "--approve"]);
    let (_, out, _) = raw(&env, &dir, &["status"]);
    assert!(out.contains("path owners: 1 of 1 protected file(s) approved"), "{out}");
    assert!(!out.contains("an owner approves with"), "{out}");
    let head = env.ok(&dir, &["status"])["head"].clone();
    write(&dir, "pay/a.txt", "3\n");
    env.ok(&dir, &["finish"]);
    let v = env.ok(&dir, &["status"]);
    let stale = json!([{ "author": "Ann <ann@example.com>", "head": head, "reason": "changed_since" }]);
    assert_eq!(v["path_owners"]["paths"][0]["stale"], stale, "{v:#}");
    assert_eq!(v["recommended_next_commands"], json!(["spruce review t1 --approve   # by an owner"]), "{v:#}");
    let (_, out, _) = raw(&env, &dir, &["status"]);
    assert!(out.contains("is for another version of it"), "{out}");
}

#[test]
fn a_stack_moves_nothing_until_its_top_is_approved() {
    for safe in [&[][..], &["--safe"]] {
        let (env, dir) = project(RULES);
        task(&env, &dir, "p", None, "free.txt");
        task(&env, &dir, "c", Some("p"), "pay/a.txt");
        let merge = |more: &[&'static str]| [safe, &["merge", "--stack", "c"][..], more].concat();
        assert_eq!(refused(&env, &dir, &merge(&[]), MISSING)["blockers"][0]["branch"], "c");
        refused(&env, &dir, &merge(&["--override", "both"]), MISSING);
        ann(&env, &dir, &["review", "c", "--approve"]);
        let v = env.ok(&dir, &merge(&[]));
        assert_eq!(v["merged"], json!(["p", "c"]), "{v:#}");
        assert_eq!(v["landings"][0]["path_owners"]["paths"], json!([]));
        assert_eq!(v["landings"][1]["path_owners"]["paths"][0]["path"], "pay/a.txt");
        assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
    }
}

/// A project with a remote, whose main has `pay/a.txt` and no rules; on it `p`, and on `p` the ready task `c`, which
/// changes that file.
fn stack_without_rules() -> (Env, PathBuf) {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    task(&env, &dir, "first", None, "pay/a.txt");
    env.ok(&dir, &["merge", "first"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.always_fetch(&dir);
    task(&env, &dir, "p", None, "free.txt");
    task(&env, &dir, "c", Some("p"), "pay/a.txt");
    (env, dir)
}

/// What `Repo::merge_blockers` has against `name`.
fn blockers(env: &Env, dir: &Path, name: &str) -> Vec<Value> {
    let opts = spruce_vcs_core::Options { git_env: env.git_env(), ..Default::default() };
    let repo = spruce_vcs_core::Repo::open(dir, opts).unwrap();
    let found = repo.merge_blockers(name, None).unwrap();
    found.iter().map(|b| serde_json::to_value(b).unwrap()).collect()
}

#[test]
fn a_stack_sees_the_rules_its_parent_adds() {
    let (env, dir) = stack_without_rules();
    env.ok(&dir, &["switch", "p"]);
    write(&dir, ".spruce/owners", RULES);
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["switch", "c"]);
    assert!(!dir.join(".spruce/owners").exists(), "c has not pulled");

    let owned = env.ok(&dir, &["status"])["path_owners"].clone();
    let path = &owned["paths"][0];
    assert_eq!((&owned["satisfied"], &path["path"]), (&json!(false), &json!("pay/a.txt")), "{owned:#}");
    assert_eq!((&path["owners"], &path["remaining"]), (&json!(["ann@example.com"]), &json!(1)), "{owned:#}");
    let found = blockers(&env, &dir, "c");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!((&found[0]["kind"], &found[0]["path_owners"]), (&json!(MISSING[0]), &owned));
    let v = refused(&env, &dir, &["merge", "--stack", "c"], MISSING);
    assert_eq!((&v["blockers"][0]["branch"], &v["blockers"][0]["path_owners"]), (&json!("c"), &owned), "{v:#}");
    let (_, page) = env.viewer(&dir, false).get("/branch/c");
    assert!(page.contains("data-owned=\"pay/a.txt\" data-satisfied=\"false\""), "{page}");
    // the parent changes nothing its own rules protect
    env.ok(&dir, &["switch", "p"]);
    assert!(env.ok(&dir, &["status"])["path_owners"].is_null());
    env.ok(&dir, &["switch", "c"]);

    ann(&env, &dir, &["review", "c", "--approve"]);
    let owned = env.ok(&dir, &["status"])["path_owners"].clone();
    let approved = (&owned["satisfied"], &owned["paths"][0]["approved_by"]);
    assert_eq!(approved, (&json!(true), &json!(["Ann <ann@example.com>"])), "{owned:#}");
    assert_eq!(blockers(&env, &dir, "c"), Vec::<Value>::new());
    let v = env.ok(&dir, &["merge", "--stack", "c"]);
    assert_eq!((&v["merged"], &v["landings"][1]["path_owners"]), (&json!(["p", "c"]), &owned), "{v:#}");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

#[test]
fn a_stack_without_rules_asks_nobody_also_when_its_parent_conflicts() {
    let (env, dir) = stack_without_rules();
    let nobody = || {
        assert!(env.ok(&dir, &["status"])["path_owners"].is_null());
        assert_eq!(blockers(&env, &dir, "c"), Vec::<Value>::new());
    };
    nobody();
    env.ok(&dir, &["switch", "--detach"]);
    task(&env, &dir, "other", None, "free.txt");
    env.ok(&dir, &["merge", "other"]);
    env.ok(&dir, &["switch", "c"]);
    assert_eq!(env.spruce(&dir, &["merge", "p", "--dry-run"]).1["error"]["kind"], "conflict");
    nobody();
}

#[test]
fn a_local_main_asks_too() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "rules", "Rules"]);
    write(&dir, ".spruce/owners", RULES);
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["merge", "rules"]);
    task(&env, &dir, "t1", None, "pay/a.txt");
    let main = || env.git(&dir, &["rev-parse", "main"]);
    let before = main();
    for args in [&["merge", "t1"][..], &["merge", "t1", "--dry-run"], &["merge", "t1", "--override", "now"]] {
        let (code, v) = env.spruce(&dir, args);
        assert_eq!((code, &v["blockers"][0]["kind"]), (9, &json!(MISSING[0])), "{v:#}");
    }
    assert_eq!(main(), before);
    ann(&env, &dir, &["review", "t1", "--approve"]);
    env.ok(&dir, &["merge", "t1"]);
    assert_ne!(main(), before);
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

#[test]
fn unusable_rules_name_the_line_and_verify_names_the_commit() {
    let (env, dir) = project(RULES);
    let out = env.root.join("outside");
    env.git(&env.root, &["clone", "-q", "remote.git", "outside"]);
    let push = |file: &str, text: &str| {
        write(&out, file, text);
        env.git(&out, &["add", "-A"]);
        env.git(&out, &["commit", "-q", "-m", "around spruce"]);
        env.git(&out, &["push", "-q", "origin", "HEAD:main"]);
        env.git(&out, &["rev-parse", "HEAD"])
    };
    let c = push("pay/a.txt", "around\n");
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!(code, 1);
    let top = &v["landings"][0];
    assert_eq!(top["commit"], json!(c));
    let found = top["violations"].as_array().unwrap();
    let owners = found.iter().find(|v| v["kind"] == "owner_evidence_missing").unwrap_or_else(|| panic!("{v:#}"));
    assert_eq!(owners["paths"], json!(["pay/a.txt"]));
    assert!(found.iter().any(|v| v["kind"] == "no_trailers" && v.get("paths").is_none()), "{v:#}");
    let (_, out, err) = raw(&env, &dir, &["verify"]);
    let text = out + &err;
    assert!(text.contains("owner_evidence_missing: pay/a.txt: ") && text.contains(&c[..10]), "{text}");

    push(".spruce/owners", "# x\n/pay/ @org/team\n");
    task(&env, &dir, "t1", None, "free.txt");
    let v = refused(&env, &dir, &["merge", "t1"], &["invalid_owner_rules"]);
    assert!(v["error"]["message"].as_str().unwrap().contains(".spruce/owners:2: @org/team is a team"), "{v:#}");
    refused(&env, &dir, &["merge", "t1", "--override", "now"], &["invalid_owner_rules"]);
    push(".spruce/owners", RULES);
    env.ok(&dir, &["merge", "t1"]);
}

#[test]
fn the_viewer_shows_the_owners_and_asks_again() {
    let (env, dir) = project(RULES);
    task(&env, &dir, "t1", None, "pay/a.txt");
    let v = env.viewer(&dir, false);
    let (_, page) = v.get("/branch/t1");
    assert!(page.contains("data-blocker=\"missing_owner_approvals\""), "{page}");
    assert!(page.contains("data-owned=\"pay/a.txt\" data-satisfied=\"false\""), "{page}");
    assert!(page.contains("spruce review t1 --approve") && !page.contains("--override"), "{page}");
    let before = refs(&env, &dir);
    let (status, to) = v.post("/branch/t1/merge", &page, &[("override", "now")]);
    assert_eq!(status, 303);
    assert_eq!(refs(&env, &dir), before);
    assert!(v.get(&to).1.contains("t1 lacks approvals of path owners for pay/a.txt"));
    // a page from when it could land: its owner has taken the approval back since, and others are fine with it
    ann(&env, &dir, &["review", "t1", "--approve"]);
    let (_, page) = v.get("/branch/t1");
    assert!(page.contains("data-satisfied=\"true\"") && !page.contains("data-blocker"), "{page}");
    ann(&env, &dir, &["review", "t1", "--request-changes", "-m", "wait"]);
    env.ok(&dir, &["review", "t1", "--approve"]);
    env.ok(&dir, &["ready"]);
    let before = refs(&env, &dir);
    let (_, to) = v.post("/branch/t1/merge", &page, &[]);
    assert_eq!(refs(&env, &dir), before);
    assert!(v.get(&to).1.contains("t1 lacks approvals of path owners"));
    ann(&env, &dir, &["review", "t1", "--approve"]);
    v.post("/branch/t1/merge", &page, &[]);
    assert_eq!(env.ok(&dir, &["branch", "show", "t1"])["status"], "merged");
}

#[test]
fn without_the_file_nothing_is_asked() {
    let (env, dir) = project("");
    // an empty file has no rules
    task(&env, &dir, "t1", None, "pay/a.txt");
    assert_eq!(env.ok(&dir, &["status"])["path_owners"]["paths"], json!([]));
    env.git(&dir, &["rm", "-q", ".spruce/owners"]);
    write(&dir, ".github/CODEOWNERS", "* @ann\n");
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["merge", "t1"]);
    task(&env, &dir, "t2", None, "pay/a.txt");
    assert!(env.ok(&dir, &["status"])["path_owners"].is_null());
    let v = env.ok(&dir, &["merge", "t2"]);
    assert!(v["path_owners"].is_null(), "{v:#}");
    assert!(env.ok(&dir, &["log", "-n", "1"])["commits"][0]["review"].is_null());
}

fn doc(p: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(p)).unwrap()
}

/// The section of `text` that begins with the heading `from`, up to the next one of the same or a higher level.
fn section<'a>(text: &'a str, from: &str) -> &'a str {
    let at = text.find(&format!("\n{from}\n")).unwrap_or_else(|| panic!("no section {from}")) + 1;
    let rest = &text[at + from.len()..];
    let end = [rest.find("\n## "), rest.find("\n### ")].into_iter().flatten().min().unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn the_example_of_the_documents_does_what_it_says() {
    use spruce_vcs_core::owners::Rules;
    let page = doc("docs/teamwork.md");
    let part = section(&page, "### Path owners: `.spruce/owners`");
    let example = part.split("```text\n").nth(1).unwrap().split("```").next().unwrap();
    let rules = Rules::parse(example, Some("/web/ @web\n")).unwrap();
    let of = |p: &str| rules.owners_of(p).map(|(o, n)| (o.join(" "), n));
    assert_eq!(of("payments/api.rs"), Some(("Ann Smith <ann@example.com> bob@example.com @cid".into(), 2)));
    assert_eq!(of("payments/docs/intro.md"), None);
    assert_eq!(of("payments/new.sql"), Some(("bob@example.com".into(), 1)));
    assert_eq!(of("web/x"), Some(("@web".into(), 1)));
    assert_eq!(of("else"), Some(("@lead".into(), 1)));
}

/// The «you check» line of the ticket, as far as a program can tell: `/payments/` is a folder of the examples and
/// nothing else. No command, option, JSON field or library code is about payments.
#[test]
fn payments_is_only_an_example_of_a_folder() {
    let env = Env::new();
    let mut help = raw(&env, &env.root, &["--help"]).1;
    for c in ["merge", "review", "verify", "status", "branch"] {
        help.push_str(&raw(&env, &env.root, &[c, "--help"]).1);
    }
    for word in ["payment", "invoice", "charge", "refund"] {
        assert!(!help.to_lowercase().contains(word), "{word} in the help");
        assert!(!doc("docs/json.md").to_lowercase().contains(word), "{word} in the JSON fields");
    }
    // in the code: comments and tests alone
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = vec![];
    for krate in std::fs::read_dir(&src).unwrap() {
        walk(&krate.unwrap().path().join("src"), &mut files);
    }
    assert!(files.iter().any(|f| f.ends_with("owners.rs")), "{files:?}");
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let code = text.split("#[cfg(test)]").next().unwrap();
        for l in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
            assert!(!l.to_lowercase().contains("payment"), "{}: {l}", f.display());
        }
    }
    for p in ["README.md", "docs/teamwork.md", "SPEC.md"] {
        for l in doc(p).lines().filter(|l| l.to_lowercase().contains("payment")) {
            assert!(l.contains("payments/"), "{p}: not a path: {l}");
        }
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match p.is_dir() {
            true => walk(&p, out),
            false if p.extension().is_some_and(|x| x == "rs") => out.push(p),
            false => {}
        }
    }
}

#[test]
fn help_and_documents_say_so() {
    let env = Env::new();
    let help = |c: &str| raw(&env, &env.root, &[c, "--help"]).1.split_whitespace().collect::<Vec<_>>().join(" ");
    let has = |name: &str, text: &str, parts: &[&str]| {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for p in parts {
            assert!(text.contains(p), "{name} does not say {p:?}");
        }
    };
    has("merge --help", &help("merge"), &[".spruce/owners", "Nothing else is bypassed: not path owners"]);
    has("verify --help", &help("verify"), &["protected files (.spruce/owners) approved by their owners"]);

    let kinds = ["missing_owner_approvals", "invalid_owner_rules"];
    let verify = ["owner_approvals_missing", "owner_evidence_missing", "owner_rules_invalid"];
    for p in ["docs/teamwork.md", "SPEC.md", "docs/json.md", "CHANGELOG.md"] {
        has(p, &doc(p), &kinds);
        has(p, &doc(p), &verify);
        has(p, &doc(p), &["Spruce-Review", ".spruce/owners", "CODEOWNERS"]);
    }
    let page = doc("docs/teamwork.md");
    has(
        "docs/teamwork.md",
        section(&page, "### Path owners: `.spruce/owners`"),
        &[
            "approvals=N",
            "include .github/CODEOWNERS",
            "CODEOWNERS alone does nothing",
            "@org/team",
            "github:@login",
            "The client enforces this",
            "`--override` does not let path owners past",
            "path_owners",
            "spruce review <task> --approve",
        ],
    );
    let spec = doc("SPEC.md");
    let table = section(&spec, "## 8. Что переносится из Oak, а что нет");
    let row = table.lines().find(|l| l.starts_with("| path owners |")).expect("a row of its own");
    assert!(row.contains("ур.0") && row.contains("verify"), "{row}");
    let row = table.lines().find(|l| l.starts_with("| write-права")).unwrap();
    assert!(row.contains('❌'), "spruce gives no write access: {row}");
    has("SPEC.md", &spec, &["Repo::merge_blockers", "landed_review"]);
    let log = doc("CHANGELOG.md");
    let fields = ["BranchMeta", "landed_review", "path_owners: Option<PathOwners>", "MissingOwnerApprovals"];
    has("CHANGELOG.md", &log, &fields);
    has(
        "CHANGELOG.md",
        &log,
        &["InvalidOwnerRules", "`Options`, `Identity`, `Adopt` and `MergeOpts` are as they were"],
    );
    for f in ["crates/spruce-vcs-py/README.md", "crates/spruce-vcs-py/spruce.pyi", "crates/spruce-vcs-py/src/lib.rs"] {
        has(f, &doc(f), &[".spruce/owners"]);
    }
    // the values the JSON can have
    let json = doc("docs/json.md");
    has(
        "docs/json.md",
        section(&json, "### Path owners"),
        &["`modified`, `mode_changed`, `type_changed`", "`changed_since`", "`not_in_review`", "`unverifiable`"],
    );
}
