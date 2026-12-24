//! `spruce merge` and the pull request it landed, from the command line: every command is a process of its own, some are
//! killed on the way. GitHub is `fake_gh.py`, which remembers; the remote is a bare repository in the test's folder.

mod common;
#[path = "common/hub.rs"]
#[allow(dead_code)]
mod hub;
use common::*;
use hub::{Hub, landed, reverted};
use std::process::{Child, Output};
use std::time::{Duration, Instant};

const EMAIL: &str = "claude@agents.example";
const PEOPLE: &str = "[[people]]\nname = \"Tester\"\nemail = \"t@example.com\"\n\n\
     [[people]]\nname = \"Claude\"\nemail = \"claude@agents.example\"\nrole = \"agent\"\non_behalf_of = \"t@example.com\"\n";
const DOWN: &str = "error connecting to api.github.com";

struct Lab {
    env: Env,
    app: PathBuf,
    bare: PathBuf,
    hub: Hub,
}

impl Lab {
    /// A project where agents may land.
    fn new() -> Lab {
        let env = Env::new();
        let (app, bare) = (env.root.join("app"), env.root.join("remote.git"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("README.md"), "hello\n").unwrap();
        env.ok(&app, &["init", "--create-remote", bare.to_str().unwrap()]);
        let hub = Hub::new(&env.root);
        let lab = Lab { env, app, bare, hub };
        lab.ok(&["start", "--name", "rules", "Rules"]);
        let file = lab.app.join(".spruce/config.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let line = text.lines().find(|l| l.contains("agent = true ")).unwrap().to_string();
        std::fs::write(&file, text.replace(&line, "agent = true")).unwrap();
        std::fs::write(lab.app.join(".spruce/people.toml"), PEOPLE).unwrap();
        lab.ok(&["finish"]);
        lab.ok(&["merge", "rules"]);
        lab.ok(&["switch", "--detach"]);
        lab
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.app, args);
        c.env("SPRUCE_GH", Hub::program()).env("FAKE_GH_DIR", &self.hub.dir).stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn start(&self, args: &[&str]) -> Child {
        self.cmd(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        let out = self.run(&[&["--json"], args].concat());
        let said = || format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "spruce {args:?}: {}", said());
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The contributor's PR `n` with a file of its own, as the ready task `pr-<n>`; its head.
    fn adopt(&self, n: u64) -> String {
        let git = |args: &[&str]| self.env.git(&self.app, args);
        git(&["fetch", "-q", "origin"]);
        git(&["switch", "-q", "--detach", "origin/main"]);
        std::fs::write(self.app.join(format!("{n}.txt")), "hello\n").unwrap();
        git(&["add", "-A"]);
        git(&["-c", "user.name=Contributor", "-c", "user.email=c@example.com", "commit", "-q", "-m", "change"]);
        let sha = git(&["rev-parse", "HEAD"]);
        git(&["push", "-q", "origin", &format!("HEAD:refs/pull/{n}/head")]);
        git(&["switch", "-q", "--detach", "origin/main"]);
        self.hub.open_pr(n, "contrib/n", "greet", &sha);
        self.ok(&["pr", "adopt", &n.to_string()]);
        self.ok(&["switch", &format!("pr-{n}")]);
        self.ok(&["ready"]);
        self.ok(&["switch", "--detach"]);
        sha
    }

    /// A ready task without a PR.
    fn task(&self, name: &str) {
        self.ok(&["start", "--name", name, name]);
        std::fs::write(self.app.join(format!("{name}.txt")), "1\n").unwrap();
        self.ok(&["finish"]);
        self.ok(&["switch", "--detach"]);
    }

    fn main(&self) -> String {
        self.env.git(&self.bare, &["rev-parse", "main"])
    }

    fn completed(&self, squash: &str) {
        assert_eq!((self.hub.comments(7), self.hub.is_open(7)), (vec![landed(7, squash)], false));
    }

    /// A hook of the remote that says it is there (`at`) and waits for `go`; then it ends with `code`.
    fn waiting_hook(&self, name: &str, code: i32) {
        let hook = self.bare.join("hooks").join(name);
        let root = self.env.root.display();
        let text = format!(
            "#!/bin/sh\ntouch '{root}/at'\nn=0\nwhile [ ! -f '{root}/go' ] && [ $n -lt 1500 ]; do sleep 0.02; \
             n=$((n+1)); done\ntouch '{root}/gone'\nexit {code}\n"
        );
        std::fs::write(&hook, text).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn until(what: &str, mut is: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !is() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("{v}"))
}

#[test]
fn a_merge_says_what_became_of_the_pull_request() {
    let lab = Lab::new();
    lab.adopt(7);
    lab.adopt(8);
    // nothing for a dry run, and it tells what a landing would do
    let v = lab.ok(&["merge", "pr-7", "--dry-run"]);
    assert_eq!(lab.hub.writes(), Vec::<String>::new(), "{v:#}");
    let v = lab.ok(&["merge", "pr-7"]);
    let squash = lab.main();
    lab.completed(&squash);
    let c = &v["pr_completion"][0];
    assert_eq!((s(&c["state"]), s(&c["pr"]), s(&c["commit"])), ("closed", "o/n#7", squash.as_str()), "{v:#}");
    assert_eq!((&c["branch_deleted"], &c["retry"], &c["why"]), (&json!(false), &Value::Null, &Value::Null));
    assert!(s(&c["comment"]).starts_with("https://github.com/o/n/pull/7#issuecomment-"));
    // a landing without one has nothing to say
    lab.task("other");
    assert_eq!(lab.ok(&["merge", "other"])["pr_completion"], json!([]));
    // for a person
    let out = text(&lab.run(&["merge", "pr-8"]));
    assert!(out.contains("closed o/n#8: https://github.com/o/n/pull/8#issuecomment-"), "{out}");
    assert_eq!(lab.hub.comments(8), [landed(8, &lab.main())]);
}

/// GitHub does not answer: main is out all the same, and the command from the warning, run as it is printed, finishes.
#[test]
fn the_warning_names_the_command_that_finishes() {
    let lab = Lab::new();
    lab.adopt(7);
    lab.hub.fault("*", "before", 99, DOWN);
    let out = lab.run(&["merge", "pr-7"]);
    let (squash, said) = (lab.main(), text(&out));
    assert!(out.status.success(), "{said}");
    let line = said.lines().find(|l| l.contains("is not completed")).unwrap_or_else(|| panic!("{said}"));
    let head = format!("pr-7 is on main as {}, its pull request o/n#7 is not completed: ", &squash[..10]);
    assert!(line.contains(&head) && line.contains(DOWN), "{line}");
    let retry = line.split_once("try again: ").unwrap().1.trim();
    assert_eq!(retry, "spruce pr sync pr-7");
    assert_eq!((lab.hub.comments(7).len(), lab.hub.is_open(7)), (0, true));
    lab.hub.heal();
    let args: Vec<&str> = retry.split(' ').skip(1).collect();
    let said = text(&lab.run(&args));
    assert!(said.contains("closed o/n#7: https://"), "{said}");
    lab.completed(&squash);
    let v = lab.ok(&args);
    assert_eq!(v["synced"]["pr_completion"][0]["state"], "closed", "{v:#}");
    assert_eq!(lab.hub.writes().len(), 2);
}

/// An agent lands it by the project's rule, alone and as a stack: the same for the pull request, and the commit names who
/// landed it for whom, and who wrote it.
#[test]
fn a_landing_by_an_agent_completes_too() {
    let lab = Lab::new();
    let head = lab.adopt(7);
    let v = lab.ok(&["merge", "pr-7", "--agent", EMAIL, "--head", &head]);
    assert_eq!(v["pr_completion"][0]["state"], "closed", "{v:#}");
    lab.completed(&lab.main());
    lab.adopt(8);
    let v = lab.ok(&["merge", "pr-8", "--stack", "--agent", EMAIL]);
    assert_eq!(v["pr_completion"][0]["pr"], "o/n#8", "{v:#}");
    assert_eq!((lab.hub.comments(8), lab.hub.is_open(8)), (vec![landed(8, &lab.main())], false));
    for at in ["main~1", "main"] {
        let msg = lab.env.git(&lab.bare, &["log", "-1", "--format=%B", at]);
        for want in [
            "Spruce-Merged-By: Claude <claude@agents.example>",
            "Tester <t@example.com>",
            "Co-authored-by: Contributor <c@example.com>",
        ] {
            assert!(msg.contains(want), "{want}: {msg}");
        }
        assert_eq!(msg.matches("Co-authored-by: ").count(), 1, "{msg}");
    }
    lab.ok(&["verify"]);
}

/// The process dies at each step with GitHub, before its request is done or after: what comes next leaves one comment.
#[test]
fn killed_while_it_talks_to_github() {
    let steps = [
        ("POST */issues/7/comments", "before"),
        ("POST */issues/7/comments", "after"),
        ("PATCH */pulls/7", "before"),
        ("PATCH */pulls/7", "after"),
    ];
    std::thread::scope(|t| {
        for (on, when) in steps {
            t.spawn(move || {
                let lab = Lab::new();
                lab.adopt(7);
                lab.hub.fault(on, when, 1, "kill");
                let out = lab.run(&["merge", "pr-7"]);
                assert_eq!(out.status.code(), None, "{on} {when}: killed: {}", text(&out));
                let squash = lab.main();
                let v = lab.ok(&["pr", "sync", "pr-7"]);
                assert_eq!(v["synced"]["pr_completion"][0]["state"], "closed", "{on} {when}: {v:#}");
                lab.completed(&squash);
                lab.ok(&["pr", "sync", "pr-7"]);
                lab.completed(&squash);
            });
        }
    });
}

/// The process dies while its push is on the way. The one that got there is completed by the next landing, the one that
/// did not never is, and is not told as a landing either.
#[test]
fn killed_while_it_pushes() {
    std::thread::scope(|t| {
        for published in [true, false] {
            t.spawn(move || {
                let lab = Lab::new();
                lab.adopt(7);
                lab.task("other");
                let before = lab.main();
                // (post-receive: main has moved already)
                lab.waiting_hook(if published { "post-receive" } else { "pre-receive" }, i32::from(!published));
                let mut merge = lab.start(&["merge", "pr-7"]);
                until("the push", || lab.env.root.join("at").exists() || merge.try_wait().unwrap().is_some());
                // (the last sync of the PR may push its record first: that one passes, or fails, as any)
                while published && lab.main() == before {
                    assert!(merge.try_wait().unwrap().is_none(), "it ended without a landing");
                    std::fs::write(lab.env.root.join("go"), "").unwrap();
                    until("the hook", || lab.env.root.join("gone").exists());
                    for f in ["go", "gone", "at"] {
                        let _ = std::fs::remove_file(lab.env.root.join(f));
                    }
                    until("the next push", || lab.env.root.join("at").exists());
                }
                merge.kill().unwrap();
                merge.wait().unwrap();
                std::fs::write(lab.env.root.join("go"), "").unwrap();
                until("the hook", || lab.env.root.join("gone").exists());
                assert_eq!(lab.main() != before, published);
                assert_eq!(lab.hub.writes(), Vec::<String>::new());
                for hook in ["post-receive", "pre-receive"] {
                    let _ = std::fs::remove_file(lab.bare.join("hooks").join(hook));
                }
                let squash = lab.main();
                let v = lab.ok(&["merge", "other"]);
                if published {
                    assert_eq!(v["pr_completion"][0]["commit"], squash.as_str(), "{v:#}");
                    lab.completed(&squash);
                } else {
                    assert_eq!(v["pr_completion"], json!([]), "{v:#}");
                    assert_eq!(lab.ok(&["pr", "sync", "pr-7"])["synced"]["pr_completion"], json!([]));
                    assert_eq!((lab.hub.writes().len(), lab.hub.is_open(7)), (0, true));
                    lab.ok(&["merge", "pr-7"]);
                    lab.completed(&lab.main());
                }
            });
        }
    });
}

/// Two syncs, one of them in another worktree, and a landing, all while the first one's comment is on its way.
#[test]
fn many_at_once_leave_one_comment() {
    let lab = Lab::new();
    lab.adopt(7);
    lab.task("other");
    lab.hub.fault("GRAPHQL viewer", "before", 1, DOWN);
    lab.ok(&["merge", "pr-7"]);
    let squash = lab.main();
    let tree = lab.env.root.join("tree");
    lab.env.git(&lab.app, &["worktree", "add", "-q", "--detach", tree.to_str().unwrap(), "origin/main"]);
    lab.hub.set(|s| s["hold"] = json!("POST */comments"));
    let posts = || lab.hub.requests().iter().filter(|r| r.starts_with("POST ")).count();
    let mut all = vec![lab.start(&["pr", "sync", "pr-7"])];
    until("the first comment", || posts() == 1);
    let mut there = lab.cmd(&["pr", "sync", "pr-7"]);
    all.push(there.current_dir(&tree).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    all.push(lab.start(&["merge", "other"]));
    until("the other landing", || lab.main() != squash);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(posts(), 1, "the others wait");
    std::fs::write(lab.hub.dir.join("go"), "").unwrap();
    for p in all {
        let out = p.wait_with_output().unwrap();
        assert!(out.status.success() && !text(&out).contains("not completed"), "{}", text(&out));
    }
    lab.completed(&squash);
    assert_eq!(lab.hub.writes().len(), 2, "{:?}", lab.hub.writes());
}

/// The revert lands while the comment is on its way: the comment tells of it in the end, and the PR stays open.
#[test]
fn a_revert_that_lands_during_the_completion() {
    let lab = Lab::new();
    lab.adopt(7);
    lab.hub.fault("GRAPHQL viewer", "before", 1, DOWN);
    lab.ok(&["merge", "pr-7"]);
    let squash = lab.main();
    let revert = s(&lab.ok(&["revert", "pr-7"])["branch"]).to_string();
    lab.ok(&["finish"]);
    lab.ok(&["switch", "--detach"]);
    lab.hub.set(|s| s["hold"] = json!("POST */comments"));
    let sync = lab.start(&["pr", "sync", "pr-7"]);
    until("the comment", || lab.hub.requests().iter().any(|r| r.starts_with("POST ")));
    let merge = lab.start(&["merge", &revert]);
    let noted = |d: std::fs::DirEntry| d.path().extension().is_some_and(|e| e == "cancelled");
    let folder = lab.app.join(".git/spruce/pr-close");
    until("the revert", || std::fs::read_dir(&folder).unwrap().flatten().any(noted));
    std::fs::write(lab.hub.dir.join("go"), "").unwrap();
    for p in [sync, merge] {
        let out = p.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }
    lab.ok(&["pr", "sync", "pr-7"]);
    assert_eq!((lab.hub.comments(7), lab.hub.is_open(7)), (vec![reverted(7, &squash, &lab.main())], true));
}

#[test]
fn an_undo_corrects_the_comment() {
    let lab = Lab::new();
    lab.adopt(7);
    lab.ok(&["merge", "pr-7"]);
    let squash = lab.main();
    let v = lab.ok(&["op", "undo"]);
    assert_eq!(v["pr_completion"][0]["state"], "cancelled", "{v:#}");
    assert_eq!((lab.hub.comments(7), lab.hub.is_open(7)), (vec![reverted(7, &squash, &lab.main())], false));
    assert_eq!(lab.ok(&["branch", "show", "pr-7"])["status"], "open");
}

/// CM lands by itself and records it: spruce never completes it, whatever runs afterwards.
#[test]
fn a_landing_recorded_for_another_program_is_left_to_it() {
    let lab = Lab::new();
    let head = lab.adopt(7);
    lab.env.git(&lab.app, &["push", "-q", "origin", &format!("{head}:main")]);
    lab.ok(&["branch", "merged", "pr-7", "--commit", &head]);
    lab.task("other");
    assert_eq!(lab.ok(&["merge", "other"])["pr_completion"], json!([]));
    assert_eq!(lab.ok(&["pr", "sync", "pr-7"])["synced"]["pr_completion"], json!([]));
    assert_eq!((lab.hub.writes().len(), lab.hub.is_open(7)), (0, true));
}

/// The settings as the documentation shows them are the defaults, spruce takes them, and the pages name what they do.
#[test]
fn the_documentation_is_what_spruce_does() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let page = |name: &str| std::fs::read_to_string(docs.join(name)).unwrap();
    let configuration = page("configuration.md");
    let blocks = configuration.split("```toml\n").skip(1).map(|b| b.split("```").next().unwrap());
    let shown: Vec<toml::Table> = blocks.filter(|b| b.contains("[pr]")).map(|b| toml::from_str(b).unwrap()).collect();
    assert!(!shown.is_empty());
    let pr = shown[0]["pr"].as_table().unwrap();
    assert_eq!(pr.len(), 2, "{pr:?}");
    assert_eq!((&pr["close_after_merge"], &pr["delete_branch_after_merge"]), (&true.into(), &false.into()));
    for name in ["configuration.md", "github.md"] {
        for word in ["close_after_merge", "delete_branch_after_merge"] {
            assert!(page(name).contains(word), "{name} does not name {word}");
        }
    }
    // the comments and the command that the page shows are the ones there are
    let github = page("github.md");
    for line in ["Landed in `main` as [", ", and reverted by [", "spruce pr sync pr-7", "op undo"] {
        assert!(github.contains(line), "{line}");
    }
    // as a project's file: turned off there, nothing is said
    let lab = Lab::new();
    lab.adopt(7);
    lab.ok(&["start", "--name", "off", "Close nothing"]);
    let file = lab.app.join(".spruce/config.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\nclose_after_merge = true "), "a new project has it: {text}");
    std::fs::write(&file, text.replace("\nclose_after_merge = true ", "\nclose_after_merge = false ")).unwrap();
    lab.ok(&["finish"]);
    lab.ok(&["merge", "off"]);
    lab.ok(&["switch", "--detach"]);
    assert_eq!(lab.ok(&["merge", "pr-7"])["pr_completion"], json!([]));
    assert_eq!((lab.hub.writes().len(), lab.hub.is_open(7)), (0, true));
}
