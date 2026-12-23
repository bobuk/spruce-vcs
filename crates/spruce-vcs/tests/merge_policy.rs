//! The merge policy from the command line and the viewer: exit code 9 with every blocker and its hint, `--override`,
//! previews and stacks; and that help and the documents say so.

mod common;
use common::*;
use spruce_vcs_core::{BlockerKind, MergeError, MergeOpts, NewCheck, Options, Outcome, Repo};

/// A project with a remote; `required` approvals in its config, on main.
fn project(required: u32) -> (Env, PathBuf) {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    if required > 0 {
        let file = dir.join(".spruce/config.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let raised = text.replace("required_approvals = 0 ", &format!("required_approvals = {required} "));
        assert_ne!(text, raised, "a new project's config names the key");
        env.ok(&dir, &["start", "--name", "policy", "Approvals"]);
        std::fs::write(&file, raised).unwrap();
        env.ok(&dir, &["finish", "--desc", "Approvals"]);
        // main does not ask for any yet, the branch's own work tree does
        env.ok(&dir, &["merge", "policy", "--override", "the first one"]);
        env.ok(&dir, &["switch", "--detach"]);
    }
    env.always_fetch(&dir);
    (env, dir)
}

/// A task with one commit, pushed, not marked ready.
fn task(env: &Env, dir: &Path, name: &str) {
    env.ok(dir, &["start", "--name", name, &format!("Task {name}")]);
    push(env, dir, name, "1\n");
}

fn push(env: &Env, dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(format!("{name}.txt")), text).unwrap();
    env.ok(dir, &["commit", "--push"]);
}

/// spruce as another person.
fn by(env: &Env, dir: &Path, who: &str, args: &[&str]) {
    let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args);
    c.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "user.name").env("GIT_CONFIG_VALUE_0", who);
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

fn kinds(blockers: &Value) -> Vec<&str> {
    blockers.as_array().unwrap().iter().map(|b| b["kind"].as_str().unwrap()).collect()
}

/// `args` end with exit 9 for exactly `want`, and no ref moved.
fn refused(env: &Env, dir: &Path, args: &[&str], want: &[&str]) -> Value {
    let before = refs(env, dir);
    let (code, v) = env.spruce(dir, args);
    assert_eq!((code, &v["error"]["kind"], &v["error"]["code"]), (9, &json!("merge_policy"), &json!(9)), "{v:#}");
    assert_eq!(kinds(&v["blockers"]), want, "{v:#}");
    assert_eq!(refs(env, dir), before, "{args:?} moved something");
    v
}

#[test]
fn every_blocker_with_its_hint() {
    let (env, dir) = project(2);
    task(&env, &dir, "t1");
    by(&env, &dir, "Ann", &["review", "t1", "--approve"]);
    by(&env, &dir, "Bob", &["review", "t1", "--request-changes", "-m", "Rename it"]);
    let all = ["not_ready", "changes_requested", "missing_approvals"];
    let v = refused(&env, &dir, &["merge", "t1"], &all);
    assert_eq!(v["ok"], false);
    let head = env.git(&dir, &["rev-parse", "t1"]);
    for b in v["blockers"].as_array().unwrap() {
        assert_eq!((&b["branch"], &b["head"]), (&json!("t1"), &json!(head)), "{b:#}");
        assert_eq!((&b["approvals"], &b["required_approvals"]), (&json!(1), &json!(2)), "{b:#}");
        assert!(b["ready_head"].is_null() && b["message"].is_string() && b["next"].is_array(), "{b:#}");
    }
    let hints = json!([
        "spruce ready   # on t1",
        "spruce review t1",
        "spruce finish   # on t1, after the fixes",
        "spruce review t1 --approve   # by a reviewer"
    ]);
    assert_eq!(v["recommended_next_commands"], hints);
    // a preview is no way to see more, online or offline
    refused(&env, &dir, &["merge", "t1", "--dry-run"], &all);
    refused(&env, &dir, &["merge", "t1", "--dry-run", "--offline"], &all);
    // for people
    let (code, _, err) = raw(&env, &dir, &["merge", "t1"]);
    assert_eq!(code, 9);
    for part in
        ["t1 is not marked ready", "Bob requested changes on t1", "1 of 2 required approval(s)", "→ spruce ready"]
    {
        assert!(err.contains(part), "{part}: {err}");
    }
}

#[test]
fn from_a_refusal_to_a_landing() {
    let (env, dir) = project(1);
    task(&env, &dir, "t1");
    refused(&env, &dir, &["merge", "t1"], &["not_ready", "missing_approvals"]);
    env.ok(&dir, &["finish"]);
    by(&env, &dir, "Ann", &["review", "t1", "--request-changes", "-m", "no"]);
    // ready again and a comment do not end the request, and status does not say merge
    env.ok(&dir, &["ready"]);
    by(&env, &dir, "Ann", &["review", "t1", "-m", "still no"]);
    refused(&env, &dir, &["merge", "t1"], &["changes_requested", "missing_approvals"]);
    let v = env.ok(&dir, &["status"]);
    assert_eq!((&v["ready"], v["changes_requested"].as_array().unwrap().len()), (&json!(true), 2), "{v:#}");
    assert!(!v["recommended_next_commands"].to_string().contains("spruce merge"), "{v:#}");
    // the fix is a new head: it needs an approval of its own
    push(&env, &dir, "t1", "2\n");
    let v = refused(&env, &dir, &["merge", "t1"], &["not_ready", "missing_approvals"]);
    assert!(v["blockers"][0]["ready_head"].is_string(), "{v:#}");
    env.ok(&dir, &["finish"]);
    by(&env, &dir, "Ann", &["review", "t1", "--approve"]);
    let v = env.ok(&dir, &["status"]);
    assert!(v["recommended_next_commands"].to_string().contains("spruce merge t1"), "{v:#}");
    let v = env.ok(&dir, &["merge", "t1", "--dry-run"]);
    assert_eq!((&v["mergeable"], &v["ready"], &v["policy_override"]), (&json!(true), &json!(true), &Value::Null));
    let v = env.ok(&dir, &["merge", "t1"]);
    // what was there before is there still
    for key in
        ["merged", "commit", "was_ready", "stat", "journals", "auto_pull", "structural", "tree", "main_before", "head"]
    {
        assert!(!v[key].is_null(), "{key}: {v:#}");
    }
    assert!(v.as_object().unwrap().contains_key("policy_override") && v["policy_override"].is_null(), "{v:#}");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

#[test]
fn an_override_is_previewed_recorded_and_shown() {
    let (env, dir) = project(0);
    task(&env, &dir, "t1");
    by(&env, &dir, "Ann", &["review", "t1", "--request-changes", "-m", "no"]);
    let want = json!({ "reason": "the shop is down", "bypassed": ["not_ready", "changes_requested"] });
    let before = refs(&env, &dir);
    let v = env.ok(&dir, &["merge", "t1", "--dry-run", "--override", "the shop is down"]);
    assert_eq!(v["policy_override"], want, "{v:#}");
    let (code, out, _) = raw(&env, &dir, &["merge", "t1", "--dry-run", "--override", "the shop is down"]);
    assert_eq!(code, 0);
    assert!(out.contains("would override the merge policy (not_ready, changes_requested: the shop is down)"), "{out}");
    assert_eq!(refs(&env, &dir), before, "a preview writes nothing");
    assert!(env.ok(&dir, &["branch", "show", "t1"])["policy_override"].is_null());

    let v = env.ok(&dir, &["merge", "t1", "--override", " the shop is down "]);
    assert_eq!((&v["policy_override"], &v["was_ready"]), (&want, &json!(false)), "{v:#}");
    let remote = env.root.join("remote.git");
    assert!(!env.git(&remote, &["for-each-ref", "refs/heads"]).contains("t1"), "the branch is gone");
    let v = env.ok(&dir, &["branch", "show", "t1"]);
    assert_eq!((&v["status"], &v["policy_override"]), (&json!("merged"), &want), "{v:#}");
    let v = env.ok(&dir, &["branch", "list", "--all"]);
    assert!(v["branches"].as_array().unwrap().iter().any(|b| b["name"] == "t1" && b["policy_override"] == want));
    let (_, out, _) = raw(&env, &dir, &["branch", "show", "t1"]);
    assert!(out.contains("not_ready, changes_requested: the shop is down"), "{out}");
    let (_, page) = env.viewer(&dir, true).get("/branch/t1");
    assert!(page.contains("Landed over the merge policy") && page.contains("the shop is down"), "{page}");
}

#[test]
fn a_bad_reason_is_a_usage_error() {
    let (env, dir) = project(0);
    task(&env, &dir, "t1");
    let before = refs(&env, &dir);
    for bad in ["", "  ", "one\ntwo"] {
        for more in [&[][..], &["--dry-run"], &["--stack"]] {
            let args = [&["merge", "t1", "--override", bad][..], more].concat();
            let (code, v) = env.spruce(&dir, &args);
            assert_eq!((code, &v["error"]["kind"]), (2, &json!("bad_override")), "{args:?}: {v:#}");
        }
    }
    assert_eq!(raw(&env, &dir, &["merge", "t1", "--override"]).0, 2, "a reason is needed");
    assert_eq!(refs(&env, &dir), before);
}

#[test]
fn a_bad_threshold_is_a_usage_error() {
    let (env, dir) = project(0);
    let personal = dir.join(".git/spruce/config.toml");
    for bad in ["-1", "0.5", "\"two\""] {
        std::fs::write(&personal, format!("[merge]\nrequired_approvals = {bad}\n")).unwrap();
        let (code, v) = env.spruce(&dir, &["status"]);
        assert_eq!((code, &v["error"]["kind"]), (2, &json!("bad_merge_policy")), "{bad}: {v:#}");
    }
}

#[test]
fn the_other_exit_codes_stay() {
    let (env, dir) = project(0);
    task(&env, &dir, "t1");
    env.ok(&dir, &["ready"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "t2", "Task t2"]);
    push(&env, &dir, "t1", "other\n");
    env.ok(&dir, &["merge", "t1"]);
    // a conflict is a conflict once the policy is met, and an override does not let it past
    let before = refs(&env, &dir);
    refused(&env, &dir, &["merge", "t2"], &["not_ready"]);
    let (code, v) = env.spruce(&dir, &["merge", "t2", "--override", "now"]);
    assert_eq!((code, &v["error"]["kind"]), (5, &json!("conflict")), "{v:#}");
    env.ok(&dir, &["ready"]);
    assert_eq!(env.spruce(&dir, &["merge", "t2"]).0, 5);
    assert_eq!(env.spruce(&dir, &["merge", "t2", "--dry-run"]).0, 5);
    // work that is not committed
    std::fs::write(dir.join("t1.txt"), "more\n").unwrap();
    assert_eq!(env.spruce(&dir, &["merge", "t2", "--override", "now"]).0, 4);
    env.git(&dir, &["checkout", "-q", "t1.txt"]);
    // merged already
    assert_eq!(env.spruce(&dir, &["merge", "t1", "--override", "now"]).0, 2);
    let main = |refs: &[String]| refs.iter().filter(|r| r.starts_with("refs/heads/main")).cloned().collect::<Vec<_>>();
    assert_eq!(main(&refs(&env, &dir)), main(&before));
    // no remote to ask
    std::fs::rename(env.root.join("remote.git"), env.root.join("gone.git")).unwrap();
    assert_eq!(env.spruce(&dir, &["merge", "t2", "--override", "now"]).0, 6);
}

#[test]
fn a_stack_is_asked_whole() {
    for safe in [&[][..], &["--safe"]] {
        let (env, dir) = project(0);
        let merge = |more: &[&'static str]| [safe, &["merge", "--stack", "c"][..], more].concat();
        task(&env, &dir, "p");
        env.ok(&dir, &["ready"]);
        env.ok(&dir, &["start", "--on", "p", "--name", "c", "Task c"]);
        push(&env, &dir, "c", "1\n");
        let v = refused(&env, &dir, &merge(&[]), &["not_ready"]);
        assert_eq!(v["blockers"][0]["branch"], "c");
        assert_eq!(v["recommended_next_commands"], json!(["spruce ready   # on c"]));
        assert_eq!(raw(&env, &dir, &merge(&["--dry-run"])).0, 2, "there is no preview of a stack");
        let v = env.ok(&dir, &merge(&["--override", "both or none"]));
        assert_eq!(v["merged"], json!(["p", "c"]), "{v:#}");
        assert!(v["landings"][0]["policy_override"].is_null(), "p was ready: {v:#}");
        assert_eq!(v["landings"][1]["policy_override"]["bypassed"], json!(["not_ready"]), "{v:#}");
        assert!(env.ok(&dir, &["branch", "show", "p"])["policy_override"].is_null());
        assert_eq!(env.ok(&dir, &["branch", "show", "c"])["policy_override"]["reason"], "both or none");
        // and one with nothing in its way
        env.ok(&dir, &["switch", "--detach"]);
        task(&env, &dir, "q");
        env.ok(&dir, &["ready"]);
        env.ok(&dir, &["start", "--on", "q", "--name", "d", "Task d"]);
        push(&env, &dir, "d", "1\n");
        env.ok(&dir, &["ready"]);
        let v = env.ok(&dir, &[safe, &["merge", "--stack", "d"]].concat());
        assert_eq!(v["merged"], json!(["q", "d"]), "{v:#}");
    }
}

#[test]
fn the_viewer_shows_the_blockers_and_asks_again() {
    let (env, dir) = project(1);
    task(&env, &dir, "t1");
    by(&env, &dir, "Ann", &["review", "t1", "--request-changes", "-m", "no"]);
    let v = env.viewer(&dir, false);
    let (_, page) = v.get("/branch/t1");
    for kind in ["not_ready", "changes_requested", "missing_approvals"] {
        assert!(page.contains(&format!("data-blocker=\"{kind}\"")), "{kind}: {page}");
    }
    assert!(page.contains("spruce merge t1 --override"), "the way past it is the command line's: {page}");
    assert!(!page.contains("name=\"override\""), "{page}");
    // the POST is refused, whatever fields it brings, and says why
    let before = refs(&env, &dir);
    let fields = [("override", "now"), ("override_reason", "now")];
    let (status, to) = v.post("/branch/t1/merge", &page, &fields);
    assert_eq!(status, 303);
    assert_eq!(refs(&env, &dir), before);
    let (_, after) = v.get(&to);
    assert!(after.contains("t1 is not marked ready") && after.contains("Ann requested changes"), "{after}");
    // the buttons make it possible to land
    v.post("/branch/t1/review", &page, &[("action", "approve"), ("text", "")]);
    env.ok(&dir, &["ready"]);
    let (_, page) = v.get("/branch/t1");
    assert!(!page.contains("data-blocker"), "{page}");
    assert!(page.contains("Ready and merges cleanly"), "{page}");
    // a page from before: another clone asked for changes since
    let other = env.root.join("other");
    env.ok(&env.root, &["clone", "remote.git", "other"]);
    by(&env, &other, "Ann", &["review", "t1", "--request-changes", "-m", "wait"]);
    let main = || env.git(&env.root.join("remote.git"), &["rev-parse", "main"]);
    let before = main();
    let (_, to) = v.post("/branch/t1/merge", &page, &[]);
    assert!(v.get(&to).1.contains("Ann requested changes"));
    assert_eq!(main(), before);
    by(&env, &other, "Ann", &["review", "t1", "--approve"]);
    env.ok(&dir, &["ready"]);
    let (_, page) = v.get("/branch/t1");
    v.post("/branch/t1/merge", &page, &[]);
    assert_ne!(main(), before);
    assert_eq!(env.ok(&dir, &["branch", "show", "t1"])["status"], "merged");
}

/// `[merge] required_checks` of this clone's own config.
fn require(dir: &Path, names: &str) {
    let config = dir.join(".git/spruce/config.toml");
    std::fs::write(config, format!("[git]\nfetch_fresh_secs = 0\n[merge]\nrequired_checks = {names}\n")).unwrap();
}

fn check(env: &Env, dir: &Path, task: &str, name: &str, outcome: &str) {
    env.ok(dir, &["check", "record", name, "--outcome", outcome, "--task", task, "--commit", task]);
}

#[test]
fn required_checks_block_until_each_succeeded_at_the_head() {
    let (env, dir) = project(0);
    task(&env, &dir, "t1");
    env.ok(&dir, &["ready"]);
    // no list, or an empty one, asks for nothing
    env.ok(&dir, &["merge", "t1", "--dry-run"]);
    require(&dir, "[]");
    env.ok(&dir, &["merge", "t1", "--dry-run"]);
    require(&dir, r#"["test", "lint all"]"#);
    let both = ["missing_checks"];
    for args in [&["merge", "t1"][..], &["merge", "t1", "--dry-run"], &["merge", "t1", "--dry-run", "--offline"]] {
        let v = refused(&env, &dir, args, &both);
        assert_eq!(v["blockers"][0]["checks"], json!(["test", "lint all"]), "{v:#}");
        let hints =
            ["spruce run --check test -- <command>   # on t1", "spruce run --check 'lint all' -- <command>   # on t1"];
        assert_eq!((&v["blockers"][0]["next"], &v["recommended_next_commands"]), (&json!(hints), &json!(hints)));
    }
    let (code, _, err) = raw(&env, &dir, &["merge", "t1"]);
    assert_eq!(code, 9);
    assert!(
        err.contains("t1 has no result of the required check(s) test, lint all at") && err.contains("--check test"),
        "{err}"
    );
    // status knows it too, and does not say merge
    let v = env.ok(&dir, &["status"]);
    assert!(v["recommended_next_commands"].to_string().contains("--check test"), "{v:#}");
    assert!(!v["recommended_next_commands"].to_string().contains("spruce merge"), "{v:#}");

    check(&env, &dir, "t1", "test", "success");
    check(&env, &dir, "t1", "lint all", "failure");
    let v = refused(&env, &dir, &["merge", "t1"], &["failed_checks"]);
    assert_eq!(v["blockers"][0]["checks"], json!(["lint all"]), "{v:#}");
    assert!(
        v["error"]["message"].as_str().unwrap().contains("the required check(s) lint all of t1 failed at"),
        "{v:#}"
    );
    // a retry: the last one counts, whichever way it went
    check(&env, &dir, "t1", "lint all", "success");
    env.ok(&dir, &["merge", "t1", "--dry-run"]);
    check(&env, &dir, "t1", "test", "failure");
    refused(&env, &dir, &["merge", "t1"], &["failed_checks"]);
    check(&env, &dir, "t1", "test", "success");
    // another name, or another case of it, is another check
    check(&env, &dir, "t1", "Test", "failure");
    env.ok(&dir, &["merge", "t1", "--dry-run"]);

    // a new head has no results; the message says where the old ones are
    let old = env.git(&dir, &["rev-parse", "t1"]);
    push(&env, &dir, "t1", "2\n");
    env.ok(&dir, &["ready"]);
    let v = refused(&env, &dir, &["merge", "t1"], &["missing_checks"]);
    let said = v["error"]["message"].as_str().unwrap();
    assert!(said.contains(&format!("test (the last result, success, is of {})", &old[..10])), "{said}");
    // one missing and one failed: two blockers
    check(&env, &dir, "t1", "test", "failure");
    refused(&env, &dir, &["merge", "t1"], &["missing_checks", "failed_checks"]);
    let run =
        |name: &str| env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["run", "--check", name, "--", "true"]).output();
    assert!(run("test").unwrap().status.success() && run("lint all").unwrap().status.success());
    let v = env.ok(&dir, &["merge", "t1"]);
    assert!(v["policy_override"].is_null(), "{v:#}");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

#[test]
fn a_branch_or_a_person_cannot_take_a_required_check_away() {
    let (env, dir) = project(0);
    let file = dir.join(".spruce/config.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\nrequired_checks = [] "), "a new project's config names the key");
    let with = |names: &str| {
        let new = text.replace("\nrequired_checks = [] ", &format!("\nrequired_checks = {names} "));
        std::fs::write(&file, new).unwrap();
    };
    env.ok(&dir, &["start", "--name", "policy", "Checks"]);
    with(r#"["test"]"#);
    env.ok(&dir, &["finish", "--desc", "Checks"]);
    // the branch's own list holds for its landing already
    refused(&env, &dir, &["merge", "policy"], &["missing_checks"]);
    check(&env, &dir, "policy", "test", "success");
    env.ok(&dir, &["merge", "policy"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "t1", "No checks"]);
    with("[]");
    env.ok(&dir, &["finish", "--desc", "No checks"]);
    require(&dir, "[]");
    let v = refused(&env, &dir, &["merge", "t1"], &["missing_checks"]);
    assert_eq!(v["blockers"][0]["checks"], json!(["test"]), "{v:#}");
    // a personal one adds
    require(&dir, r#"["mine", "test"]"#);
    let v = refused(&env, &dir, &["merge", "t1"], &["missing_checks"]);
    let mut names: Vec<&str> =
        v["blockers"][0]["checks"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["mine", "test"], "{v:#}");
    for bad in ["\"test\"", "[1]", "[\"\"]", "[\"a\\nb\"]"] {
        require(&dir, bad);
        let (code, v) = env.spruce(&dir, &["status"]);
        assert_eq!((code, &v["error"]["kind"]), (2, &json!("bad_merge_policy")), "{bad}: {v:#}");
    }
}

#[test]
fn an_override_lets_checks_past_but_not_owners() {
    let (env, dir) = project(0);
    env.ok(&dir, &["start", "--name", "owners", "Owners"]);
    std::fs::write(dir.join(".spruce/owners"), "/t2.txt  ann@example.com\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Owners"]);
    env.ok(&dir, &["merge", "owners"]);
    require(&dir, r#"["test", "lint"]"#);
    env.ok(&dir, &["switch", "--detach"]);
    task(&env, &dir, "t1");
    env.ok(&dir, &["ready"]);
    check(&env, &dir, "t1", "lint", "failure");
    let want = json!({ "reason": "CI is down", "bypassed": ["missing_checks", "failed_checks"] });
    let v = env.ok(&dir, &["merge", "t1", "--dry-run", "--override", "CI is down"]);
    assert_eq!(v["policy_override"], want, "{v:#}");
    assert_eq!(env.ok(&dir, &["merge", "t1", "--override", "CI is down"])["policy_override"], want);
    assert_eq!(env.ok(&dir, &["branch", "show", "t1"])["policy_override"], want);
    env.ok(&dir, &["switch", "--detach"]);
    task(&env, &dir, "t2");
    env.ok(&dir, &["ready"]);
    refused(&env, &dir, &["merge", "t2"], &["missing_checks", "missing_owner_approvals"]);
    refused(&env, &dir, &["merge", "t2", "--override", "CI is down"], &["missing_owner_approvals"]);
}

#[test]
fn each_task_of_a_stack_needs_its_own_checks() {
    let (env, dir) = project(0);
    require(&dir, r#"["test"]"#);
    task(&env, &dir, "p");
    env.ok(&dir, &["ready"]);
    env.ok(&dir, &["start", "--on", "p", "--name", "c", "Task c"]);
    push(&env, &dir, "c", "1\n");
    env.ok(&dir, &["ready"]);
    // a result of c, at the commit of p too, says nothing of p
    check(&env, &dir, "c", "test", "success");
    env.ok(&dir, &["check", "record", "test", "--outcome", "success", "--task", "c", "--commit", "p"]);
    let v = refused(&env, &dir, &["merge", "--stack", "c"], &["missing_checks"]);
    assert_eq!((&v["blockers"][0]["branch"], &v["blockers"][0]["checks"]), (&json!("p"), &json!(["test"])), "{v:#}");
    check(&env, &dir, "p", "test", "failure");
    refused(&env, &dir, &["merge", "--stack", "c"], &["failed_checks"]);
    check(&env, &dir, "p", "test", "success");
    let v = env.ok(&dir, &["merge", "--stack", "c"]);
    assert_eq!(v["merged"], json!(["p", "c"]), "{v:#}");
}

#[test]
fn the_library_and_the_viewer_ask_for_checks_on_every_attempt() {
    let (env, dir) = project(0);
    require(&dir, r#"["test", "lint"]"#);
    task(&env, &dir, "t1");
    env.ok(&dir, &["ready"]);
    let head = env.git(&dir, &["rev-parse", "t1"]);
    let repo = Repo::open(&dir, Options { git_env: env.git_env(), ..Options::from_config() }).unwrap();
    let kinds =
        |found: &[spruce_vcs_core::Blocker]| found.iter().map(|b| (b.kind, b.checks.clone())).collect::<Vec<_>>();
    let test = || vec!["test".to_string()];
    let both = || vec!["test".to_string(), "lint".to_string()];
    assert_eq!(kinds(&repo.merge_blockers("t1", None).unwrap()), [(BlockerKind::MissingChecks, both())]);
    let record = |outcome, name: &str| {
        repo.record_check(&NewCheck {
            task: Some("t1".into()),
            commit: Some(head.clone()),
            ..NewCheck::new(name, outcome)
        })
    };
    record(Outcome::Failure, "test").unwrap();
    record(Outcome::Success, "lint").unwrap();
    let before = refs(&env, &dir);
    let e = repo.branch_merge("t1", &MergeOpts::default()).unwrap_err();
    let MergeError::Policy { blockers } = &e else { panic!("{e:?}") };
    assert_eq!(kinds(blockers), [(BlockerKind::FailedChecks, test())]);
    assert_eq!((e.slug(), refs(&env, &dir)), ("merge_policy", before.clone()));

    // the viewer: the page says why, the button does not land it
    let v = env.viewer(&dir, false);
    let (_, page) = v.get("/branch/t1");
    assert!(page.contains("data-blocker=\"failed_checks\"") && page.contains("spruce run --check test"), "{page}");
    let (_, to) = v.post("/branch/t1/merge", &page, &[("override", "now")]);
    assert!(v.get(&to).1.contains("the required check(s) test of t1 failed"));
    assert_eq!(refs(&env, &dir), before);
    record(Outcome::Success, "test").unwrap();
    let (_, page) = v.get("/branch/t1");
    assert!(!page.contains("data-blocker"), "{page}");
    // a failure that came after the page was made, from another clone
    env.ok(&env.root, &["clone", "remote.git", "other"]);
    let other = env.root.join("other");
    env.ok(&other, &["check", "record", "lint", "--outcome", "failure", "--task", "t1", "--commit", &head]);
    let main = || env.git(&env.root.join("remote.git"), &["rev-parse", "main"]);
    let was = main();
    let (_, to) = v.post("/branch/t1/merge", &page, &[]);
    assert!(v.get(&to).1.contains("the required check(s) lint of t1 failed"));
    assert_eq!(main(), was);
    record(Outcome::Success, "lint").unwrap();
    repo.branch_merge("t1", &MergeOpts::default()).unwrap();
    assert_ne!(main(), was);
}

#[test]
fn an_undo_of_a_landing_needs_checks_too() {
    let (env, dir) = project(0);
    task(&env, &dir, "t1");
    env.ok(&dir, &["ready"]);
    env.ok(&dir, &["merge", "t1"]);
    require(&dir, r#"["test"]"#);
    let v = refused(&env, &dir, &["op", "undo"], &["missing_checks"]);
    assert!(v["error"]["message"].as_str().unwrap().contains("the results of required checks"), "{v:#}");
}

#[test]
fn help_and_documents_say_so() {
    let env = Env::new();
    let help = |c: &str| {
        let (code, out, _) = raw(&env, &env.root, &[c, "--help"]);
        assert_eq!(code, 0);
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let has = |name: &str, text: &str, parts: &[&str]| {
        for p in parts {
            assert!(text.contains(p), "{name} does not say {p:?}");
        }
    };
    let merge = help("merge");
    has(
        "merge --help",
        &merge,
        &["--override <REASON>", "merge.required_approvals", "required_checks", "exit 9", "Nothing else is bypassed"],
    );
    let review = help("review");
    has("review --help", &review, &["--approve", "ends a change request", "cannot land until an approval"]);
    assert!(!review.contains("or `spruce ready`"), "{review}");

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let doc = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    let ids =
        ["merge_policy", "not_ready", "changes_requested", "missing_approvals", "required_approvals", "--override"];
    let checks = ["missing_checks", "failed_checks", "required_checks"];
    for p in ["docs/teamwork.md", "SPEC.md", "docs/json.md"] {
        has(p, &doc(p), &ids);
        has(p, &doc(p), &checks);
    }
    has("docs/ci.md", &doc("docs/ci.md"), &checks);
    has("CHANGELOG.md", &doc("CHANGELOG.md"), &checks);
    has("docs/commands.md", &doc("docs/commands.md"), &["| 9 |", "9 `MergePolicy`", "merge_blockers"]);
    has("docs/configuration.md", &doc("docs/configuration.md"), &["bad_merge_policy"]);
    has("SPEC.md", &doc("SPEC.md"), &["exit 9", "Repo::merge_blockers", "policy_override"]);
    has("docs/json.md", &doc("docs/json.md"), &["policy_override", "bypassed", "bad_override", "ready_head"]);
    has(".spruce/config.toml", &doc(".spruce/config.toml"), &["[merge]", "required_approvals = 0"]);
    // what CM has to change, in the version that brings it (whichever section it is in by now)
    let log = doc("CHANGELOG.md");
    has("CHANGELOG.md", &log, &ids);
    has("CHANGELOG.md", &log, &["MergeOpts", "override_reason", "MergeError", "Repo::merge_blockers", "exit code 9"]);
}
