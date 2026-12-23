//! Threads on lines between a task and its pull request, both ways, through a `gh` of the test's own: a script that hands
//! every call to a GitHub in this process, which keeps comments and threads, and can lose an answer or refuse a call.

mod common;
use common::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Hands its arguments over as files and waits for the answer.
const SCRIPT: &str = r#"#!/bin/sh
r=$(mktemp -d "$FAKE_GH_DIR/call-XXXXXX") || exit 1
printf '%s\0' "$@" >"$r/args"
: >"$r/ready"
n=0
while [ ! -f "$r/code" ]; do
  n=$((n + 1)); [ $n -lt 1000 ] || { echo "no answer from the test" >&2; exit 1; }
  sleep 0.01
done
cat "$r/err" >&2
cat "$r/out"
exit "$(cat "$r/code")"
"#;

type Answer = Result<Value, String>;

#[derive(Clone, Debug)]
struct Fault {
    /// What a call has to have in its arguments.
    on: String,
    error: String,
    /// GitHub did it, and only its answer is lost.
    done: bool,
    times: usize,
}

#[derive(Default)]
struct State {
    head: String,
    comments: Vec<Value>,
    /// (node, id of the first comment, who resolved it)
    threads: Vec<(String, u64, Option<String>)>,
    reviews: Vec<Value>,
    faults: Vec<Fault>,
    /// Every call that changes something, as (path or mutation, fields).
    writes: Vec<(String, Vec<(String, String)>)>,
    last: u64,
}

impl State {
    fn id(&mut self) -> u64 {
        self.last += 1;
        300 + self.last
    }

    /// `seconds` order the comments.
    fn add(&mut self, login: &str, mut c: Value) -> u64 {
        let id = self.id();
        c["id"] = json!(id);
        c["user"] = json!({ "login": login, "id": 9, "type": "User" });
        c["created_at"] = json!(format!("2026-12-01T12:{:02}:{:02}Z", self.last / 60, self.last % 60));
        c["html_url"] = json!(format!("https://github.com/o/n/pull/7#discussion_r{id}"));
        for (k, original) in [("line", "original_line"), ("start_line", "original_start_line")] {
            if c.get(original).is_none() {
                c[original] = c[k].clone();
            }
        }
        for k in ["commit_id", "original_commit_id"] {
            if c.get(k).is_none() {
                c[k] = json!(self.head);
            }
        }
        if c["in_reply_to_id"].is_null() {
            self.threads.push((format!("PRRT_{id}"), id, None));
        }
        self.comments.push(c);
        id
    }

    /// Somebody comments on GitHub's page.
    fn says(&mut self, login: &str, body: &str, path: &str, side: &str, (from, to): (u64, u64)) -> u64 {
        let mut c = json!({ "body": body, "path": path, "side": side, "line": to });
        if from != to {
            c["start_line"] = json!(from);
            c["start_side"] = json!(side);
        }
        self.add(login, c)
    }

    fn answers(&mut self, login: &str, body: &str, to: u64) -> u64 {
        let mut c = self.comments.iter().find(|c| c["id"] == to).expect("a comment").clone();
        c["body"] = json!(body);
        c["in_reply_to_id"] = json!(to);
        self.add(login, c)
    }

    fn resolved(&mut self, root: u64, by: Option<&str>) {
        self.threads.iter_mut().find(|t| t.1 == root).expect("a thread").2 = by.map(String::from);
    }

    fn bodies(&self) -> Vec<&str> {
        self.comments.iter().map(|c| c["body"].as_str().unwrap()).collect()
    }

    fn fail(&mut self, on: &str, error: &str, done: bool, times: usize) {
        self.faults.push(Fault { on: on.into(), error: error.into(), done, times });
    }

    fn call(&mut self, args: &[String]) -> Answer {
        let all = args.join(" ");
        let fault = self.faults.iter_mut().find(|f| f.times > 0 && all.contains(&f.on));
        let fault = fault.map(|f| {
            f.times -= 1;
            f.clone()
        });
        match fault {
            Some(f) if !f.done => {
                self.note(args);
                Err(f.error)
            }
            Some(f) => {
                self.answer(args)?;
                Err(f.error)
            }
            None => self.answer(args),
        }
    }

    fn fields(args: &[String]) -> Vec<(String, String)> {
        args.windows(2)
            .filter(|w| w[0] == "-f" || w[0] == "-F")
            .map(|w| w[1].split_once('=').unwrap())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn note(&mut self, args: &[String]) {
        let of = |a: &[String]| match a {
            [_, x, post, path, ..] if x == "-X" && post == "POST" => Some(path.clone()),
            [_, g, ..] if g == "graphql" => {
                let q = Self::fields(a).remove(0).1;
                ["unresolveReviewThread", "resolveReviewThread"].iter().find(|m| q.contains(**m)).map(|m| m.to_string())
            }
            _ => None,
        };
        if let Some(what) = of(args) {
            self.writes.push((what, Self::fields(args)));
        }
    }

    fn answer(&mut self, args: &[String]) -> Answer {
        self.note(args);
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let fields = Self::fields(args);
        let field = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let pulls = "repos/o/n/pulls/7";
        let who = |login: &str| json!({ "login": login, "id": 1 });
        match a[..] {
            ["repo", "view", "--json", _] => Ok(json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" })),
            ["api", "graphql", ..] => {
                let q = field("query").unwrap();
                if q.contains("eviewThread(input") {
                    let node = field("id").unwrap();
                    let t = self.threads.iter_mut().find(|t| t.0 == node).ok_or("gh: Could not resolve to a node")?;
                    t.2 = (!q.contains("unresolve")).then(|| "me".to_string());
                    return Ok(json!({ "data": { "thread": { "id": node } } }));
                }
                if !q.contains("reviewThreads") {
                    return Ok(json!({ "data": { "repository": { "pullRequest": { "reviewDecision": null } } } }));
                }
                assert!(a.windows(2).any(|w| w == ["-F", "number=7"]), "{a:?}");
                // two on a page
                let from: usize = field("after").map_or(0, |c| c.parse().unwrap());
                let nodes: Vec<Value> = self.threads.iter().skip(from).take(2).map(|(node, root, by)| {
                    json!({ "id": node, "isResolved": by.is_some(), "resolvedBy": by.as_ref().map(|l| json!({ "login": l })),
                            "comments": { "nodes": [{ "databaseId": root }] } })
                }).collect();
                let info = json!({ "hasNextPage": from + 2 < self.threads.len(), "endCursor": (from + 2).to_string() });
                Ok(json!({ "data": { "repository": { "pullRequest": {
                    "reviewThreads": { "pageInfo": info, "nodes": nodes } } } } }))
            }
            ["api", "-X", "POST", path, ..] => {
                let body = field("body").unwrap();
                if let Some(root) = path.strip_prefix(&format!("{pulls}/comments/")) {
                    let root = root.strip_suffix("/replies").unwrap().parse().unwrap();
                    let id = self.answers("me", &body, root);
                    return Ok(self.comments.iter().find(|c| c["id"] == id).unwrap().clone());
                }
                assert_eq!(path, format!("{pulls}/comments"), "nothing else is ever sent");
                for typed in ["line", "start_line"] {
                    assert!(!a.windows(2).any(|w| w[0] == "-f" && w[1].starts_with(&format!("{typed}="))));
                }
                let num = |k: &str| field(k).map(|n| n.parse::<u64>().unwrap());
                let c = json!({ "body": body, "path": field("path"), "side": field("side"), "line": num("line"),
                                "start_line": num("start_line"), "start_side": field("start_side"),
                                "commit_id": field("commit_id") });
                self.add("me", c);
                Ok(self.comments.last().unwrap().clone())
            }
            ["api", path] if path == pulls => Ok(json!({
                "number": 7, "title": "Change", "state": "open", "html_url": "https://github.com/o/n/pull/7",
                "user": who("contrib"), "created_at": "2026-12-01T10:00:00Z", "body": "A change",
                "head": { "ref": "change", "sha": self.head, "repo": { "full_name": "contrib/n" } },
                "base": { "ref": "main" } })),
            ["api", "--paginate", path] if path.starts_with(&format!("{pulls}/comments")) => Ok(json!(self.comments)),
            ["api", "--paginate", path] if path.starts_with(&format!("{pulls}/reviews")) => Ok(json!(self.reviews)),
            ["api", "--paginate", path] if path.contains("check-runs") => Ok(json!({ "check_runs": [] })),
            ["api", "--paginate", _] => Ok(json!([])),
            ["api", _] => Ok(json!({ "statuses": [] })),
            _ => Err(format!("fake gh: no route for {a:?}")),
        }
    }
}

struct World {
    env: Env,
    dir: PathBuf,
    calls: PathBuf,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Drop for World {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn serve(calls: PathBuf, state: Arc<Mutex<State>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        let found: Vec<PathBuf> = std::fs::read_dir(&calls).into_iter().flatten().flatten().map(|e| e.path()).collect();
        for call in found.iter().filter(|c| c.join("ready").exists()) {
            std::fs::remove_file(call.join("ready")).unwrap();
            let args = std::fs::read_to_string(call.join("args")).unwrap();
            let args: Vec<String> = args.trim_end_matches('\0').split('\0').map(String::from).collect();
            let (code, out, err) = match state.lock().unwrap_or_else(|e| e.into_inner()).call(&args) {
                Ok(v) => ("0", v.to_string(), String::new()),
                Err(e) => ("1", String::new(), e),
            };
            std::fs::write(call.join("out"), out).unwrap();
            std::fs::write(call.join("err"), err).unwrap();
            std::fs::write(call.join("code.new"), code).unwrap();
            std::fs::rename(call.join("code.new"), call.join("code")).unwrap();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn fill(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

impl World {
    /// PR 7 is the task `pr-7`: line 5 of `a.txt` changed, line 8 deleted; `old.txt` is `new.txt` with line 2 changed.
    fn new() -> World {
        let env = Env::new();
        let dir = env.root.join("a");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), fill(20)).unwrap();
        std::fs::write(dir.join("old.txt"), fill(9)).unwrap();
        env.ok(&dir, &["init", "--create-remote", env.root.join("remote.git").to_str().unwrap()]);
        env.git(&dir, &["switch", "-q", "-c", "contrib", "origin/main"]);
        std::fs::write(dir.join("a.txt"), fill(20).replace("line 5\n", "five\n").replace("line 8\n", "")).unwrap();
        env.git(&dir, &["mv", "old.txt", "new.txt"]);
        std::fs::write(dir.join("new.txt"), fill(9).replace("line 2\n", "two\n")).unwrap();
        env.git(&dir, &["commit", "-qam", "change"]);
        let head = env.git(&dir, &["rev-parse", "HEAD"]);
        env.git(&dir, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
        env.git(&dir, &["switch", "-q", "--detach", "origin/main"]);
        env.git(&dir, &["branch", "-q", "-D", "contrib"]);

        let calls = env.root.join("fake-gh");
        std::fs::create_dir_all(&calls).unwrap();
        std::fs::write(env.root.join("gh"), SCRIPT).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(env.root.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = Arc::new(Mutex::new(State { head, ..State::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (c, s, t) = (calls.clone(), state.clone(), stop.clone());
        std::thread::spawn(move || serve(c, s, t));
        let w = World { env, dir, calls, state, stop };
        w.ok(&["pr", "adopt", "7"]);
        w.ok(&["switch", "pr-7"]);
        w.ok(&["ready"]);
        w
    }

    fn github(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.dir, args);
        c.env("SPRUCE_GH", self.env.root.join("gh")).env("FAKE_GH_DIR", &self.calls).stdin(Stdio::null());
        c
    }

    fn spruce(&self, args: &[&str]) -> (i32, Value) {
        let out = self.command(&[&["--json"], args].concat()).output().unwrap();
        (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, v) = self.spruce(args);
        assert_eq!(code, 0, "spruce {args:?}: {v:#}");
        v
    }

    fn human(&self, args: &[&str]) -> String {
        String::from_utf8(self.command(args).output().unwrap().stdout).unwrap()
    }

    fn sync(&self) -> Value {
        self.ok(&["pr", "sync"])["synced"].clone()
    }

    fn start(&self, args: &[&str]) -> String {
        self.ok(&[&["review"], args].concat())["thread"]["id"].as_str().unwrap().to_string()
    }

    fn thread(&self, id: &str) -> Value {
        self.ok(&["review", "--thread", id])["thread"].clone()
    }

    fn threads(&self) -> Vec<Value> {
        self.ok(&["review"])["threads"].as_array().unwrap().clone()
    }

    fn blocked(&self) -> bool {
        let v = self.ok(&["review"]);
        let requested = v["changes_requested"].as_bool().unwrap();
        // the pull request's summaries and the policy say the same
        assert_eq!(self.ok(&["pr", "show"])["changes_requested"], requested);
        assert_eq!(self.ok(&["pr", "list"])["tasks"][0]["changes_requested"], requested);
        assert_eq!(self.ok(&["status"])["changes_requested"].as_array().unwrap().is_empty(), !requested);
        requested
    }
}

fn field<'a>(w: &'a (String, Vec<(String, String)>), k: &str) -> Option<&'a str> {
    w.1.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

const COMMENTS: &str = "repos/o/n/pulls/7/comments";

#[test]
fn threads_replies_and_resolutions_go_both_ways() {
    let w = World::new();
    let range = w.start(&["--at", "a.txt:4-5", "--request-fix", "-m", "Spell it out"]);
    let deleted = w.start(&["--at", "a.txt:8", "--side", "old", "-m", "Why gone?"]);
    let renamed = w.start(&["--at", "old.txt:2", "--side", "old", "-m", "It was fine"]);
    w.ok(&["review", "--reply", &range, "-m", "All of them"]);
    assert_eq!(w.thread(&range)["github"]["unsent"], "not sent yet: spruce pr sync");
    let v = w.sync();
    assert_eq!((&v["sent"], &v["unsent"], &v["threads"]), (&json!(4), &json!([]), &json!(0)), "{v:#}");
    assert_eq!(v["changes_requested"], true);
    let head = w.github().head.clone();
    let writes = std::mem::take(&mut w.github().writes);
    let sent: Vec<_> = writes
        .iter()
        .map(|x| {
            let f = |k| field(x, k).unwrap_or("-").to_string();
            (x.0.as_str(), f("path"), f("side"), f("start_line"), f("start_side"), f("line"))
        })
        .collect();
    let s = String::from;
    let root = w.thread(&range)["github"]["comment_id"].as_u64().unwrap();
    let reply_to = format!("{COMMENTS}/{root}/replies");
    assert_eq!(
        sent,
        [
            (COMMENTS, s("a.txt"), s("RIGHT"), s("4"), s("RIGHT"), s("5")),
            (&reply_to, s("-"), s("-"), s("-"), s("-"), s("-")),
            (COMMENTS, s("a.txt"), s("LEFT"), s("-"), s("-"), s("8")),
            // by its new name, as GitHub has it
            (COMMENTS, s("new.txt"), s("LEFT"), s("-"), s("-"), s("2")),
        ]
    );
    assert_eq!(field(&writes[0], "commit_id"), Some(head.as_str()));
    let body = field(&writes[0], "body").unwrap();
    assert_eq!(body, format!("Spell it out\n\n<sub>Tester · requests a fix · spruce</sub>\n<!-- spruce:{range} -->"));
    assert!(field(&writes[1], "body").unwrap().starts_with("All of them\n\n<sub>Tester · spruce</sub>\n"));

    // over there: a range, an answer, a resolution
    let (theirs, answer) = {
        let mut g = w.github();
        let theirs = g.says("rev", "Say hi", "a.txt", "RIGHT", (10, 11));
        let answer = g.answers("rev", "Done", root);
        let gone = g.comments.iter().find(|c| c["side"] == "LEFT" && c["path"] == "a.txt").unwrap()["id"].as_u64();
        g.resolved(gone.unwrap(), Some("lead"));
        (theirs, answer)
    };
    let v = w.sync();
    assert_eq!((&v["threads"], &v["sent"], &v["line_comments"]), (&json!(1), &json!(0), &json!(2)), "{v:#}");
    let id = format!("gh-{theirs}");
    let t = w.thread(&id);
    assert_eq!((&t["author"], &t["text"]), (&json!("github:@rev"), &json!("Say hi")));
    assert_eq!(t["original"]["snippet"], "line 11\nline 12");
    assert_eq!((&t["original"]["commit"], &t["original"]["side"]), (&json!(head), &json!("new")));
    assert_eq!((&t["current"]["start_line"], &t["current"]["end_line"]), (&json!(10), &json!(11)));
    assert_eq!(t["blocking"], false, "GitHub has no requested fixes");
    let want = json!({ "thread_id": format!("PRRT_{theirs}"), "comment_id": theirs, "resolved": false, "unsent": null,
                       "url": format!("https://github.com/o/n/pull/7#discussion_r{theirs}"), "resolution_unsent": null });
    assert_eq!(t["github"], want);
    let r = w.thread(&range)["replies"].clone();
    let said: Vec<_> = r.as_array().unwrap().iter().map(|x| (&x["author"], &x["text"])).collect();
    assert!(
        said.contains(&(&json!("Tester"), &json!("All of them")))
            && said.contains(&(&json!("github:@rev"), &json!("Done")))
    );
    assert_eq!(said.len(), 2);
    assert!(r.as_array().unwrap().iter().any(|x| x["github"]["comment_id"] == answer));
    let t = w.thread(&deleted);
    assert_eq!((&t["state"], &t["resolved"]["author"]), (&json!("resolved"), &json!("github:@lead")));

    // and back
    w.ok(&["review", "--resolve", &id, "-m", "It does now"]);
    w.ok(&["review", "--resolve", &range]);
    w.ok(&["review", "--reopen", &deleted]);
    assert!(!w.blocked());
    let v = w.sync();
    assert_eq!((&v["sent"], &v["unsent"], &v["changes_requested"]), (&json!(4), &json!([]), &json!(false)), "{v:#}");
    {
        let g = w.github();
        let names: Vec<&str> = g.writes.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names.iter().filter(|n| **n == "resolveReviewThread").count(), 2, "{names:?}");
        assert_eq!(names.iter().filter(|n| **n == "unresolveReviewThread").count(), 1, "{names:?}");
        assert!(names.contains(&format!("{COMMENTS}/{theirs}/replies").as_str()), "{names:?}");
        let open: Vec<bool> = g.threads.iter().map(|t| t.2.is_none()).collect();
        assert_eq!(open, [false, true, true, false]);
    }
    // who resolved it here is kept, though `gh` did it there
    assert_eq!(w.thread(&range)["resolved"]["author"], "Tester");

    // again, and again: nothing moves
    let (threads, before) = (w.threads(), w.github().comments.len());
    w.github().writes.clear();
    for _ in 0..2 {
        let v = w.sync();
        let new = ["sent", "threads", "line_comments"].map(|k| v[k].clone());
        assert_eq!((new, &v["unsent"]), ([json!(0), json!(0), json!(0)], &json!([])));
    }
    assert_eq!(w.threads(), threads);
    let after = {
        let g = w.github();
        (g.comments.len(), g.writes.len())
    };
    assert_eq!(after, (before, 0));
    assert_eq!(w.thread(&renamed)["original"]["path"], "old.txt");

    // reopened over there: the fix is asked for again
    w.github().resolved(root, None);
    assert_eq!(w.sync()["changes_requested"], true);
    assert!(w.blocked());
    assert_eq!(w.spruce(&["merge", "pr-7"]).0, 9);
}

#[test]
fn only_threads_of_the_task_with_the_pull_request_are_sent() {
    let w = World::new();
    let key = format!("AK{}ABCDEFGHIJKLMNOP", "IA");
    w.ok(&["review", "-m", "A general word"]);
    w.ok(&["review", "--approve", "-m", "Fine by me"]);
    w.ok(&["journal", "record", "--type", "note", "--session", "s1", "--summary", "Private step"]);
    w.start(&["--at", "a.txt:5", "-m", &format!("Not {key} here")]);
    w.ok(&["start", "--name", "other", "Other"]);
    std::fs::write(w.dir.join("o.txt"), "o\n").unwrap();
    w.ok(&["finish"]);
    w.start(&["other", "--at", "o.txt:1", "-m", "Of another task"]);
    assert_ne!(w.spruce(&["pr", "sync", "other"]).0, 0, "it has no pull request");
    w.ok(&["pr", "sync", "pr-7"]);
    w.ok(&["pr", "sync", "pr-7"]);
    let g = w.github();
    assert_eq!(g.writes.len(), 1, "{:?}", g.writes);
    let all = format!("{:?}", g.writes);
    for private in ["A general word", "Fine by me", "Private step", "Of another task", key.as_str()] {
        assert!(!all.contains(private), "{private}: {all}");
    }
    assert!(field(&g.writes[0], "body").unwrap().contains(" here\n\n<sub>Tester · spruce</sub>"), "{all}");
    drop(g);
    let v = w.ok(&["review", "other"]);
    assert_eq!(v["threads"][0]["github"], Value::Null);
}

#[test]
fn an_answer_that_got_lost_is_found_and_nothing_is_sent_twice() {
    let w = World::new();
    // the same words, on the same lines, twice; and twice in one thread
    let (one, two) = (w.start(&["--at", "a.txt:5", "-m", "Same"]), w.start(&["--at", "a.txt:5", "-m", "Same"]));
    for _ in 0..2 {
        w.ok(&["review", "--reply", &one, "-m", "Same"]);
    }
    w.github().fail(&format!("spruce:{one} "), "gh: Bad Gateway (HTTP 502)", true, 1);
    let v = w.sync();
    // its replies wait for it; the other thread went
    let unsent: Vec<&Value> = v["unsent"].as_array().unwrap().iter().map(|u| &u["thread"]).collect();
    assert_eq!((unsent, &v["sent"]), (vec![&json!(one); 3], &json!(1)), "{v:#}");
    assert!(v["unsent"][0]["reason"].as_str().unwrap().contains("502"));
    assert!(w.human(&["review", "--thread", &one]).contains("not on the pull request: "));
    // now an answer to a reply gets lost, with the connection
    let first = w.thread(&one)["replies"][0]["id"].as_str().unwrap().to_string();
    w.github().fail(
        &format!("spruce:{first} "),
        "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com",
        true,
        1,
    );
    let v = w.sync();
    assert_eq!(v["unsent"].as_array().unwrap().len(), 2, "nothing more is tried without a connection: {v:#}");
    // somebody over there says the same: another message
    let theirs = {
        let mut g = w.github();
        let root = g.comments.iter().find(|c| c["body"].as_str().unwrap().contains(&one)).unwrap()["id"].as_u64();
        g.answers("rev", "Same", root.unwrap())
    };
    w.ok(&["review", "--resolve", &one]);
    w.github().fail("resolveReviewThread", "gh: Bad Gateway (HTTP 502)", true, 1);
    let v = w.sync();
    assert_eq!(v["unsent"].as_array().unwrap().len(), 1, "{v:#}");
    assert_eq!(v["unsent"][0]["message"], "resolution");
    let v = w.sync();
    assert_eq!((&v["unsent"], &v["sent"]), (&json!([]), &json!(0)), "{v:#}");
    let g = w.github();
    assert_eq!(g.comments.len(), 5, "{:#?}", g.bodies());
    // every message is itself on both sides
    assert_eq!(g.bodies().iter().collect::<std::collections::HashSet<_>>().len(), 5, "each once");
    let said = |c: &Value| (c["id"].to_string(), c["body"].as_str().unwrap().to_string());
    let expect: Vec<(String, String)> = g.comments.iter().map(said).collect();
    drop(g);
    let of = |id: &Value| {
        let id = id.to_string();
        expect.iter().find(|(i, _)| *i == id).unwrap().1.clone()
    };
    for id in [&one, &two] {
        let t = w.thread(id);
        assert!(of(&t["github"]["comment_id"]).ends_with(&format!("<!-- spruce:{id} -->")));
        for r in t["replies"].as_array().unwrap() {
            assert_eq!(r["text"], "Same");
            let (rid, body) = (r["id"].as_str().unwrap(), of(&r["github"]["comment_id"]));
            match rid.strip_prefix("gh-") {
                Some(n) => assert_eq!((n, body.as_str()), (theirs.to_string().as_str(), "Same")),
                None => assert!(body.ends_with(&format!("<!-- spruce:{rid} -->"))),
            }
        }
    }
    let t = w.thread(&one);
    assert_eq!((t["replies"].as_array().unwrap().len(), &t["github"]["resolved"]), (3, &json!(true)));
    assert_eq!(w.threads().len(), 2);
}

#[test]
fn what_github_refuses_stays_here_with_the_reason() {
    let w = World::new();
    let refusal = "gh: Validation Failed (HTTP 422)\npull_request_review_thread.line must be part of the diff";
    w.github().fail("line=19", refusal, false, 99);
    let far = w.start(&["--at", "a.txt:19", "--request-fix", "-m", "Not in the diff"]);
    let near = w.start(&["--at", "a.txt:5", "-m", "In it"]);
    w.ok(&["review", "--reply", &far, "-m", "Still"]);
    let v = w.sync();
    assert_eq!((&v["sent"], v["unsent"].as_array().unwrap().len()), (&json!(1), 2), "{v:#}");
    assert_eq!((&v["unsent"][0]["thread"], &v["unsent"][0]["message"]), (&json!(far), &json!(far)));
    let t = w.thread(&far);
    assert!(t["github"]["unsent"].as_str().unwrap().contains("line must be part of the diff"), "{t:#}");
    assert_eq!(t["replies"][0]["github"]["unsent"], "its thread is not on the pull request");
    assert!(w.blocked(), "it asks for its fix all the same");
    assert!(
        w.human(&["review"]).contains("(not on the pull request: gh api -X POST: gh: Validation Failed (HTTP 422)")
    );
    assert!(
        w.human(&["pr", "sync"])
            .contains(&format!("not sent: {far} of thread {far}: gh api -X POST: gh: Validation Failed"))
    );
    let viewer = w.env.viewer(&w.dir, true);
    assert!(viewer.get("/branch/pr-7").1.contains("not on GitHub: gh api -X POST: gh: Validation Failed (HTTP 422)"));
    // it is not asked again and again
    let tried = |w: &World| w.github().writes.iter().filter(|x| field(x, "line") == Some("19")).count();
    assert_eq!(tried(&w), 1);
    // a resolution GitHub does not allow
    w.github().fail("resolveReviewThread", "gh: Resource not accessible by integration (HTTP 403)", false, 1);
    w.ok(&["review", "--resolve", &near]);
    let v = w.sync();
    assert!(
        v["unsent"].as_array().unwrap().iter().any(|u| u["message"] == "resolution" && u["thread"] == near.as_str())
    );
    let t = w.thread(&near);
    assert_eq!(t["state"], "resolved", "here it is resolved");
    assert!(t["github"]["resolution_unsent"].as_str().unwrap().contains("not accessible"), "{t:#}");
    w.sync();
    assert_eq!(w.thread(&near)["github"]["resolution_unsent"], Value::Null, "tried again");
    // another head of the pull request may have the line in its diff
    {
        let mut g = w.github();
        g.faults.clear();
        g.head = "f".repeat(40);
    }
    let v = w.sync();
    assert_eq!((&v["unsent"], &v["sent"]), (&json!([]), &json!(2)), "{v:#}");
    assert_eq!(tried(&w), 2);
}

#[test]
fn comments_on_older_versions_come_with_what_they_were_made_on() {
    let w = World::new();
    let old = w.github().head.clone();
    // the pull request goes on; GitHub has no line for the comment any more
    let text = std::fs::read_to_string(w.dir.join("a.txt")).unwrap();
    std::fs::write(w.dir.join("a.txt"), format!("first\n{}", text.replace("five\n", "5\n"))).unwrap();
    w.ok(&["finish"]);
    let head = w.env.git(&w.dir, &["rev-parse", "HEAD"]);
    let (stale, moved, unknown, file) = {
        let mut g = w.github();
        g.head = head.clone();
        let at = |line: u64, commit: &str| {
            json!({ "body": "Hm", "path": "a.txt", "side": "RIGHT", "line": null, "original_line": line,
                    "commit_id": head, "original_commit_id": commit })
        };
        let stale = g.add("rev", at(5, &old));
        let moved = g.add("rev", at(10, &old));
        let mut c = at(3, &"0".repeat(40));
        c["diff_hunk"] = json!("@@ -1,2 +1,3 @@\n line 0\n-gone\n+was here\n+<b>and this</b>");
        let unknown = g.add("rev", c);
        // a comment on a whole file
        let file = g.add(
            "rev",
            json!({ "body": "This file", "path": "a.txt", "side": "RIGHT", "line": null,
                                        "original_line": null, "subject_type": "file" }),
        );
        (stale, moved, unknown, file)
    };
    w.sync();
    let t = w.thread(&format!("gh-{stale}"));
    assert_eq!((&t["outdated"], &t["current"]), (&json!(true), &Value::Null));
    let o = &t["original"];
    assert_eq!((&o["commit"], &o["start_line"], &o["snippet"]), (&json!(old), &json!(5), &json!("five")));
    let t = w.thread(&format!("gh-{moved}"));
    assert_eq!((&t["original"]["start_line"], &t["current"]["start_line"]), (&json!(10), &json!(11)), "{t:#}");
    let t = w.thread(&format!("gh-{unknown}"));
    assert_eq!((&t["outdated"], &t["original"]["snippet"]), (&json!(true), &json!("<b>and this</b>")));
    assert_eq!(t["original"]["before"], json!(["line 0", "was here"]));
    // no lines: a comment of the pull request alone
    assert_eq!(w.threads().len(), 3);
    assert!(w.ok(&["pr", "show"])["timeline"].as_array().unwrap().iter().any(|i| i["id"] == file));
    // they are not sent back, and can be answered
    assert_eq!(w.github().writes.len(), 0);
    w.ok(&["review", "--reply", &format!("gh-{unknown}"), "-m", "Gone since"]);
    assert_eq!(w.sync()["sent"], 1);
    assert_eq!(w.github().writes[0].0, format!("{COMMENTS}/{unknown}/replies"));
}

#[test]
fn an_answer_with_pr_reply_is_in_the_thread_once() {
    let w = World::new();
    let theirs = w.github().says("rev", "Why?", "a.txt", "RIGHT", (5, 5));
    let ours = w.start(&["--at", "a.txt:4", "-m", "Here"]);
    w.sync();
    let root = w.thread(&ours)["github"]["comment_id"].to_string();
    for to in [theirs.to_string(), root] {
        let v = w.ok(&["pr", "reply", "--to", &to, "--body", "Because"]);
        assert_eq!(v["to"].to_string(), to);
    }
    let sent = w.github().comments.len();
    let v = w.sync();
    assert_eq!((&v["sent"], &v["threads"], &v["line_comments"]), (&json!(0), &json!(0), &json!(0)), "{v:#}");
    assert_eq!((sent, w.github().comments.len()), (4, 4));
    for id in [format!("gh-{theirs}"), ours] {
        let replies = w.thread(&id)["replies"].clone();
        assert_eq!(replies.as_array().unwrap().len(), 1, "{replies:#}");
        assert_eq!((&replies[0]["text"], &replies[0]["author"]), (&json!("Because"), &json!("github:@me")));
    }
}

#[test]
fn a_verdict_of_github_and_a_requested_fix_are_two_things() {
    let w = World::new();
    let fix = w.start(&["--at", "a.txt:5", "--request-fix", "-m", "Rename"]);
    let review = |g: &mut State, state: &str, time: &str| {
        let (id, head) = (g.id(), g.head.clone());
        g.reviews.push(json!({ "id": id, "user": { "login": "rev", "id": 2 }, "state": state, "body": "Words",
                               "submitted_at": time, "commit_id": head }));
    };
    review(&mut w.github(), "CHANGES_REQUESTED", "2099-12-01T12:00:00Z");
    let v = w.sync();
    assert_eq!((&v["verdicts"], &v["changes_requested"]), (&json!(1), &json!(true)));
    let open = w.ok(&["review"])["open"].clone();
    let open: Vec<(&Value, &Value)> = open.as_array().unwrap().iter().map(|o| (&o["author"], &o["thread"])).collect();
    assert_eq!(open, [(&json!("github:@rev"), &Value::Null), (&json!("Tester"), &json!(fix))]);
    review(&mut w.github(), "APPROVED", "2099-12-01T13:00:00Z");
    assert_eq!(w.sync()["changes_requested"], true, "the approval ends the verdict, not the fix");
    let open = w.ok(&["review"])["open"].clone();
    assert_eq!((open.as_array().unwrap().len(), &open[0]["thread"]), (1, &json!(fix)));
    w.ok(&["review", "--resolve", &fix]);
    assert_eq!(w.sync()["changes_requested"], false);
    assert!(!w.blocked());
}

#[test]
fn the_fields_are_documented() {
    let w = World::new();
    w.github().says("rev", "Why?", "a.txt", "RIGHT", (4, 5));
    let id = w.start(&["--at", "a.txt:5", "-m", "x"]);
    w.ok(&["review", "--reply", &id, "-m", "y"]);
    let synced = w.sync();
    let shown = w.ok(&["pr", "show"]);
    assert_eq!(shown["threads"], w.ok(&["review"])["threads"], "one model");
    let line = shown["timeline"].as_array().unwrap().iter().find(|i| i["type"] == "line_comment").unwrap();
    assert_eq!((&line["start_line"], &line["line"]), (&json!(4), &json!(5)));
    let docs = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/json.md")).unwrap();
    let ours = |list: &Value| list.as_array().unwrap().iter().find(|t| t["id"] == id.as_str()).unwrap().clone();
    let (thread, link) = (&ours(&shown["threads"]), &ours(&shown["discussion"]["thread"]));
    for v in [&synced, thread, &thread["github"], &thread["replies"][0], &thread["replies"][0]["github"], line, link] {
        for k in v.as_object().unwrap_or_else(|| panic!("{v}")).keys() {
            assert!(docs.contains(&format!("`{k}`")), "docs/json.md does not mention `{k}`");
        }
    }
    for k in ["comment_id", "url", "unsent"] {
        assert!(thread["replies"][0]["github"].get(k).is_some(), "{k}");
    }
}
