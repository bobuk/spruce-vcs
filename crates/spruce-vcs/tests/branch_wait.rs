//! `spruce branch wait`: events made by another clone while the wait runs, timeout, `--from`.

mod common;
use common::*;
use std::process::Child;
use std::time::{Duration, Instant};

/// An agent clone `a` with a finished branch `add-feature`, and a reviewer clone `b`.
fn setup(env: &Env) -> (PathBuf, PathBuf) {
    let a = env.root.join("a");
    let b = env.root.join("b");
    let remote = env.root.join("remote.git");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hello\n").unwrap();
    env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    env.ok(&a, &["start", "Add feature"]);
    std::fs::write(a.join("feature.txt"), "v1\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Add feature"]);
    env.ok(&env.root, &["clone", remote.to_str().unwrap(), b.to_str().unwrap()]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    (a, b)
}

/// `spruce --json branch wait ARGS...` in the background, from the state of a `--timeout 0` wait taken first: an
/// event that comes before the background wait takes its own baseline is not missed, however slow the machine.
fn spawn_wait(env: &Env, dir: &Path, args: &[&str]) -> Child {
    let mut a = vec!["branch", "wait", "--interval", "1", "--timeout", "0"];
    a.extend_from_slice(args);
    let (_, v) = env.spruce(dir, &a);
    let state = v["state"].as_str().unwrap_or_else(|| panic!("no state: {v:#}")).to_string();
    let mut a = vec!["--json", "branch", "wait", "--interval", "1", "--timeout", "60"];
    a.extend_from_slice(args);
    a.extend_from_slice(&["--from", &state]);
    let c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a).stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
    let child = c.unwrap();
    // let it take its baseline and poll once before anything happens
    std::thread::sleep(Duration::from_millis(1500));
    child
}

fn finish(child: Child) -> (i32, Value) {
    let out = child.wait_with_output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&out.stdout)));
    (out.status.code().unwrap_or(-1), v)
}

fn next(v: &Value) -> Vec<String> {
    v["recommended_next_commands"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect()
}

#[test]
fn waits_for_a_review_from_another_clone() {
    let env = Env::new();
    let (a, b) = setup(&env);

    // nothing happens: exit 3, with the state to continue from
    let t = Instant::now();
    let (code, v) = env.spruce(&a, &["branch", "wait", "--timeout", "1", "--interval", "1"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (3, Some("timeout")), "{v:#}");
    assert!(t.elapsed() < Duration::from_secs(20));
    assert_eq!(v["name"], "add-feature");
    assert_eq!(v["waited_for"], json!(["merged", "closed", "review"]));
    let state = v["state"].as_str().unwrap().to_string();
    assert_eq!(next(&v), [format!("spruce branch wait add-feature --from {state}")]);

    // a comment from the reviewer's clone ends the wait (the current branch is the default)
    let w = spawn_wait(&env, &a, &[]);
    env.ok(&b, &["review", "add-feature", "--comment", "Why v1?"]);
    let (code, v) = finish(w);
    assert_eq!(code, 0, "{v:#}");
    assert_eq!((v["event"].as_str(), v["events"].clone()), (Some("review"), json!(["review"])), "{v:#}");
    assert_eq!(v["comments"].as_array().unwrap().len(), 1);
    assert_eq!(
        (v["comments"][0]["verdict"].as_str(), v["comments"][0]["text"].as_str()),
        (Some("comment"), Some("Why v1?"))
    );
    assert_eq!(v["before"].as_str(), Some(&*state));
    assert_ne!(v["state"], v["before"]);
    assert_eq!(v["branch"]["status"], "open");
    let n = next(&v);
    assert_eq!(n[0], "spruce review add-feature", "{n:?}");
    assert_eq!(n[1], format!("spruce branch wait add-feature --from {}", v["state"].as_str().unwrap()));

    // a change request: review, and the ready flag went away
    let w = spawn_wait(&env, &a, &["add-feature", "--for", "review,ready"]);
    env.ok(&b, &["review", "add-feature", "--request-changes", "--comment", "Make it v2"]);
    let (code, v) = finish(w);
    assert_eq!((code, v["events"].clone()), (0, json!(["review", "ready"])), "{v:#}");
    assert_eq!(v["comments"][0]["verdict"], "request_changes");
    assert_eq!(v["branch"]["ready"], false);
    assert!(next(&v).last().unwrap().ends_with(" --for review,ready"), "{v:#}");
}

#[test]
fn from_catches_what_happened_before_the_call() {
    let env = Env::new();
    let (a, b) = setup(&env);
    let (code, v) = env.spruce(&a, &["branch", "wait", "--timeout", "0", "--interval", "1"]);
    assert_eq!(code, 3, "{v:#}");
    let state = v["state"].as_str().unwrap().to_string();

    // the comment arrives, and this clone fetches it before the next wait
    env.ok(&b, &["review", "add-feature", "--comment", "One more thing"]);
    env.ok(&a, &["branch", "list"]);
    let (code, v) = env.spruce(&a, &["branch", "wait", "--timeout", "1", "--interval", "1"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (3, Some("timeout")), "already seen: {v:#}");

    // with the state of the previous wait it is not missed
    let (code, v) = env.spruce(&a, &["branch", "wait", "--timeout", "1", "--interval", "1", "--from", &state]);
    assert_eq!((code, v["event"].as_str()), (0, Some("review")), "{v:#}");
    assert_eq!(v["comments"][0]["text"], "One more thing");
    assert_eq!(v["before"].as_str(), Some(&*state));

    // a state that is not one
    let (code, v) = env.spruce(&a, &["branch", "wait", "--from", "abc", "--timeout", "0"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_state")), "{v:#}");
    let (code, v) = env.spruce(&a, &["branch", "wait", "--for", "landed", "--timeout", "0"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_event")), "{v:#}");
    let (code, v) = env.spruce(&a, &["branch", "wait", "nope", "--timeout", "0"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_branch")), "{v:#}");
}

#[test]
fn merged_pushed_and_main() {
    let env = Env::new();
    let (a, b) = setup(&env);

    // the agent pushes again: `pushed` (and the ready flag is gone with the old head), seen from the other clone
    let w = spawn_wait(&env, &b, &["add-feature", "--for", "pushed,ready"]);
    std::fs::write(a.join("feature.txt"), "v2\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    let (code, v) = finish(w);
    assert_eq!((code, v["events"].clone()), (0, json!(["ready", "pushed"])), "{v:#}");
    assert_eq!(v["event"], "ready");
    assert_eq!(v["branch"]["head"].as_str().unwrap(), env.git(&a, &["rev-parse", "HEAD"]));
    env.ok(&a, &["finish", "--desc", "Add feature v2"]);

    // another task lands: main moved; the agent is told to pull
    let w = spawn_wait(&env, &a, &["--for", "main"]);
    env.ok(&b, &["start", "--name", "other", "Other"]);
    std::fs::write(b.join("other.txt"), "x\n").unwrap();
    env.ok(&b, &["finish", "--desc", "Other"]);
    let landed = env.ok(&b, &["merge", "other"])["commit"].as_str().unwrap().to_string();
    let (code, v) = finish(w);
    assert_eq!((code, v["event"].as_str()), (0, Some("main")), "{v:#}");
    assert_eq!(v["main"].as_str(), Some(&*landed));
    assert_eq!(next(&v)[0], "spruce pull", "{v:#}");

    // the branch is merged by the reviewer
    let w = spawn_wait(&env, &a, &[]);
    let merged = env.ok(&b, &["merge", "add-feature"])["commit"].as_str().unwrap().to_string();
    let (code, v) = finish(w);
    assert_eq!((code, v["events"].clone()), (0, json!(["merged"])), "{v:#}");
    assert_eq!(v["branch"]["merged_as"].as_str(), Some(&*merged));
    assert_eq!(next(&v), ["spruce status"], "nothing left to wait for: {v:#}");

    // merged is a state: a later wait says so at once
    let (code, v) = env.spruce(&a, &["branch", "wait", "add-feature", "--timeout", "30"]);
    assert_eq!((code, v["event"].as_str()), (0, Some("merged")), "{v:#}");
}
