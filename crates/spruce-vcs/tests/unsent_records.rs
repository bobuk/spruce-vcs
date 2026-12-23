//! Records (tasks, marks, locks) this clone accepted and the remote has not taken yet: no fetch loses them, and the next
//! push that goes through delivers them. What both sides changed is kept twice until a person decides.

mod common;
use common::*;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Adopt, Error, Identity, Main, Options, Repo};
use std::collections::BTreeMap;

const TASKS: &str = "refs/spruce/branches/";
const LOCKS: &str = "refs/spruce/locks/table";

/// A bare remote and a clone `app` of it with the published tasks `old1` and `old2`.
struct World {
    env: Env,
    app: PathBuf,
    remote: PathBuf,
}

fn world() -> World {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let w = World { app: env.root.join("app"), remote: env.root.join("remote.git"), env };
    w.config(&w.app, "");
    for name in ["old1", "old2"] {
        w.published(name);
    }
    w
}

impl World {
    fn config(&self, dir: &Path, first: &str) {
        std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
        let text = format!("{first}\n[journal]\npush = \"none\"\n[git]\nfetch_fresh_secs = 0\n");
        std::fs::write(dir.join(".git/spruce/config.toml"), text).unwrap();
    }

    fn open(&self, dir: &Path) -> Repo {
        self.open_with(dir, |_| {})
    }

    fn open_with(&self, dir: &Path, change: impl Fn(&mut Options)) -> Repo {
        let git_env = [("GIT_CONFIG_GLOBAL", self.env.gitconfig.to_str().unwrap()), ("GIT_CONFIG_NOSYSTEM", "1")];
        let identity = Identity { name: "Tester".into(), email: "t@example.com".into(), signing_key: None };
        let mut o = Options {
            identity: Some(identity),
            git_env: git_env.map(|(k, v)| (k.to_string(), v.to_string())).to_vec(),
            ..Options::default()
        };
        change(&mut o);
        Repo::open(dir, o).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        self.env.git(&self.app, args)
    }

    /// A task published by this clone.
    fn published(&self, name: &str) {
        let r = self.open(&self.app);
        self.git(&["branch", name, "origin/main"]);
        r.branch_adopt(Adopt { name: name.into(), description: name.into(), push: true, ..Adopt::default() }).unwrap();
    }

    /// Another clone with the records of the remote.
    fn mate(&self) -> (PathBuf, Repo) {
        self.clone_as("mate")
    }

    fn clone_as(&self, name: &str) -> (PathBuf, Repo) {
        self.env.ok(&self.env.root, &["clone", self.remote.to_str().unwrap(), name]);
        let dir = self.env.root.join(name);
        self.config(&dir, "");
        let r = self.open(&dir);
        (dir, r)
    }

    /// The id of a ref in a repository; empty when it has none.
    fn id(&self, dir: &Path, name: &str) -> String {
        self.env.git(dir, &["for-each-ref", "--format=%(objectname)", name])
    }

    fn here(&self, name: &str) -> String {
        self.id(&self.app, &format!("{TASKS}{name}"))
    }

    fn there(&self, name: &str) -> String {
        self.id(&self.remote, &format!("{TASKS}{name}"))
    }

    /// Every record of a repository.
    fn records(&self, dir: &Path) -> BTreeMap<String, String> {
        let mut args = vec!["for-each-ref", "--format=%(refname) %(objectname)"];
        args.extend(["refs/spruce/branches", "refs/spruce/marks", "refs/spruce/locks", "refs/marks"]);
        let out = self.env.git(dir, &args);
        out.lines().filter_map(|l| l.split_once(' ')).map(|(r, i)| (r.into(), i.into())).collect()
    }

    /// The remote refuses each ref that matches `refs` (a shell pattern); it still answers fetches.
    fn refuse(&self, refs: &str) {
        script(&self.remote.join("hooks/update"), &format!("case \"$1\" in {refs}) exit 1;; esac"));
    }

    fn accept(&self) {
        std::fs::remove_file(self.remote.join("hooks/update")).unwrap();
    }

    /// `records` of `status` and of `doctor`, which say the same.
    fn left(&self, dir: &Path) -> Value {
        // (doctor tells all it knows also when a remote that is away makes it fail)
        let (status, (_, doctor)) = (self.env.ok(dir, &["status"]), self.env.spruce(dir, &["doctor"]));
        assert_eq!(status["records"], doctor["records"]);
        status["records"].clone()
    }

    /// (pending, conflicts, held) of a clone whose records are shared.
    fn counts(&self, dir: &Path) -> (u64, u64, u64) {
        let v = self.left(dir);
        let n = |k: &str| v[k].as_u64().unwrap_or_else(|| panic!("no {k}: {v:#}"));
        assert_eq!(v["conflicted"].as_array().unwrap().len() as u64, n("conflicts"));
        assert_eq!((&v["mode"], &v["reason"]), (&json!("remote"), &Value::Null));
        (n("pending"), n("conflicts"), n("held"))
    }

    /// Lines about records in what a command says to a person.
    fn text(&self, dir: &Path, command: &str) -> Vec<String> {
        let out = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &[command]).output().unwrap();
        assert!(out.status.success(), "{command}: {}", String::from_utf8_lossy(&out.stderr));
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        // (`$ ...`: a command doctor gives for what the lines say)
        let said = out.lines().map(str::trim).filter(|l| l.contains("record") && !l.starts_with("$ "));
        said.map(String::from).collect()
    }

    /// Task `name` landed on main as a merge train does it: main pushed with plain git, the record only written here.
    /// Returns the record's commit and the landing.
    fn landed(&self, r: &Repo, name: &str) -> (String, String) {
        self.git(&["fetch", "-q", "origin"]);
        let dir = self.env.root.join(format!("train-{name}"));
        let git = |args: &[&str]| self.env.git(&dir, args);
        self.git(&["worktree", "add", "-q", "--detach", dir.to_str().unwrap(), "origin/main"]);
        git(&["switch", "-q", "-c", &format!("work-{name}")]);
        std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "work"]);
        let mut m = record(r, name, Status::Merged);
        m.head = git(&["rev-parse", "HEAD"]);
        m.ready_head = Some(m.head.clone());
        m.merged_by = Some("Tester <t@example.com>".into());
        git(&["switch", "-q", "--detach", "origin/main"]);
        git(&["merge", "-q", "--squash", &m.head]);
        git(&["commit", "-q", "-m", &format!("{}\n\n{}", m.description, meta::trailers(&m))]);
        let landing = git(&["rev-parse", "HEAD"]);
        git(&["push", "-q", "origin", "HEAD:main"]);
        m.merged_as = Some(landing.clone());
        (write(r, &m, "merged"), landing)
    }
}

fn script(file: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn record(r: &Repo, name: &str, status: Status) -> BranchMeta {
    let head = r.main_head().unwrap();
    BranchMeta {
        name: name.into(),
        author: "Tester".into(),
        base: head.clone(),
        head,
        status,
        description: format!("Task {name}"),
        ..BranchMeta::default()
    }
}

/// `m` written over what this clone has of the task, and accepted here.
fn write(r: &Repo, m: &BranchMeta, event: &str) -> String {
    let old = r.git.rev(&meta::meta_ref(&m.name));
    let parents: Vec<String> = old.iter().cloned().chain([m.head.clone()]).collect();
    let c = meta::write(&r.git, m, &parents, event).unwrap();
    r.update_local(&[RefUpdate { src: Some(c.clone()), dst: meta::meta_ref(&m.name), expect: old }]).unwrap();
    c
}

fn merged(r: &Repo, name: &str) -> String {
    let m = record(r, name, Status::Merged);
    write(r, &BranchMeta { merged_as: Some(m.head.clone()), ..m }, "merged")
}

/// An edit of the task `name` with this text.
fn edit(r: &Repo, name: &str, text: &str) -> String {
    let (m, _) = meta::read(&r.git, name).unwrap().unwrap();
    write(r, &BranchMeta { description: text.into(), ..m }, text)
}

fn delete(r: &Repo, name: &str) {
    let old = r.git.rev(&meta::meta_ref(name));
    r.update_local(&[RefUpdate { src: None, dst: meta::meta_ref(name), expect: old }]).unwrap();
}

/// Send what waits, as a program does it.
fn retry(r: &Repo) -> Result<(), Error> {
    r.push(&[])
}

/// A record that is one file, made here: a mark with the commit it points to, or the lock table.
fn accepted_file(r: &Repo, refs: &[&str], file: &str, text: &str) -> String {
    let blob = r.write_blob(text.as_bytes()).unwrap();
    let tree = r.write_tree(&[(file.into(), blob)]).unwrap();
    let main = r.main_head().unwrap();
    let old = r.git.rev(refs[0]);
    let parents = if refs.len() > 1 { vec![main.clone()] } else { old.iter().cloned().collect() };
    let c = r.write_commit(&tree, &parents, &format!("create {main}")).unwrap();
    let mut ups = vec![RefUpdate { src: Some(c.clone()), dst: refs[0].into(), expect: old }];
    ups.extend(refs.get(1).map(|t| RefUpdate { src: Some(main), dst: t.to_string(), expect: None }));
    r.update_local(&ups).unwrap();
    c
}

fn mark(r: &Repo, name: &str) -> String {
    let main = r.main_head().unwrap();
    let text = format!("format = 1\nname = \"{name}\"\ntarget = \"{main}\"\ncreated = \"\"\nauthor = \"Tester\"\n");
    accepted_file(r, &[&format!("refs/spruce/marks/{name}"), &format!("refs/marks/{name}")], "mark.toml", &text)
}

fn lock(r: &Repo, path: &str) -> String {
    let text = format!("[[lock]]\npath = \"{path}\"\nbranch = \"old1\"\nowner = \"Tester\"\ntime = \"\"\n");
    accepted_file(r, &[LOCKS], "locks.toml", &text)
}

/// The bug: the record is here, its push is refused, a fetch is answered. One handle does all of it.
fn survives(names: &[&str]) {
    let w = world();
    let r = w.open(&w.app);
    let made: Vec<(String, String)> = names.iter().map(|n| w.landed(&r, n)).collect();
    w.refuse("refs/spruce/*");
    for (n, (id, _)) in names.iter().zip(&made) {
        let to = format!("{id}:{TASKS}{n}");
        let pushed = w.env.cmd("git", &w.app, &["push", "-q", "origin", &to]).output().unwrap();
        assert!(!pushed.status.success(), "the remote refuses it");
        assert_eq!(&w.here(n), id, "{n} is here after the refused push");
    }
    let check = |when: &str| {
        for (n, (id, landing)) in names.iter().zip(&made) {
            assert_eq!(&w.here(n), id, "{n} {when}");
            let m = r.branch(n).unwrap();
            assert_eq!((m.status, m.merged_as.as_ref()), (Status::Merged, Some(landing)), "{n} {when}");
        }
    };
    r.fetch().unwrap();
    check("after the fetch");
    let verify = |r: &Repo, when: &str| {
        let report = r.verify().unwrap();
        let bad: Vec<_> = report.checked.iter().flat_map(|c| &c.violations).collect();
        assert!(bad.is_empty(), "{when}: {bad:?}");
    };
    verify(&r, "here");

    // still refused, then taken: by the public API, with the same handle
    assert_eq!(retry(&r).unwrap_err().slug, "remote_rejected");
    r.fetch().unwrap();
    check("after a second refusal");
    assert_eq!(w.counts(&w.app), (names.len() as u64, 0, 0));
    w.accept();
    r.fetch().unwrap();
    retry(&r).unwrap();
    for (n, (id, _)) in names.iter().zip(&made) {
        assert_eq!(&w.there(n), id, "{n} on the remote");
    }
    assert_eq!(w.counts(&w.app), (0, 0, 0));

    // once more changes nothing, there or here
    let all = w.records(&w.remote);
    assert_eq!(w.records(&w.app), all);
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!((w.records(&w.app), w.records(&w.remote)), (all.clone(), all.clone()));
    // and everybody gets them
    let (dir, mate) = w.mate();
    assert_eq!(w.records(&dir), all);
    verify(&mate, "in another clone");
}

#[test]
fn one_new_task_survives_a_fetch() {
    survives(&["new"]);
}

#[test]
fn two_new_tasks_survive_a_fetch() {
    survives(&["new1", "new2"]);
}

#[test]
fn an_edit_of_a_published_task_survives_a_fetch() {
    survives(&["old1"]);
}

/// The key's owner refuses to sign for a push, as a password manager's SSH agent asks; later they allow it.
#[test]
fn a_refused_ssh_signature() {
    let w = world();
    let (ssh, refused) = (w.env.root.join("ssh"), w.env.root.join("refused"));
    // what git runs for the remote is the last argument
    let refuse =
        "echo 'sign_and_send_pubkey: signing failed for ED25519 \"key\" from agent: agent refused operation' >&2
        echo 'git@example.invalid: Permission denied (publickey).' >&2; exit 255";
    let text = format!(
        "for what; do :; done\ncase \"$what\" in git-receive-pack*) if [ -e '{}' ]; then {refuse}; fi;; esac\n\
         exec sh -c \"$what\"",
        refused.display()
    );
    script(&ssh, &text);
    w.git(&["config", "core.sshCommand", ssh.to_str().unwrap()]);
    w.git(&["remote", "set-url", "origin", &format!("ssh://git@example.invalid{}", w.remote.display())]);
    let r = w.open(&w.app);
    r.fetch().unwrap();
    let config = std::fs::read(w.app.join(".git/config")).unwrap();
    let (id, landing) = w.landed(&r, "new");
    std::fs::write(&refused, "").unwrap();
    let e = retry(&r).unwrap_err();
    assert!(e.message.contains("agent refused operation"), "{e:?}");
    r.fetch().unwrap();
    assert_eq!((w.here("new"), w.counts(&w.app)), (id.clone(), (1, 0, 0)));
    std::fs::remove_file(&refused).unwrap();
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!(w.there("new"), id);
    assert_eq!(r.branch("new").unwrap().merged_as, Some(landing));
    assert_eq!(std::fs::read(w.app.join(".git/config")).unwrap(), config, "no key setting was changed");
}

/// Each step in a process of its own, and the change made by a handle that is gone.
#[test]
fn separate_processes_and_a_new_handle() {
    let w = world();
    let id = merged(&w.open(&w.app), "new");
    w.refuse("refs/spruce/*");
    w.env.ok(&w.app, &["log"]);
    assert_eq!(w.here("new"), id);
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    w.accept();
    let r = w.open(&w.app);
    r.fetch().unwrap();
    assert_eq!(w.here("new"), id);
    // the next `spruce push`, of whatever it is
    w.env.ok(&w.app, &["switch", "old1"]);
    let v = w.env.ok(&w.app, &["push"]);
    assert_eq!((w.there("new"), &v["records_sent"]), (id, &json!([format!("{TASKS}new")])), "{v:#}");
    assert_eq!(w.counts(&w.app), (0, 0, 0));
}

/// A push of something else that the remote takes brings them along; one it refuses for them alone still counts.
#[test]
fn other_pushes_take_them_along() {
    let w = world();
    let r = w.open(&w.app);
    let id = merged(&r, "new");
    w.refuse(&format!("{TASKS}new"));
    r.branch_ready("old1", Some("origin/main"), Some("Ready".into())).unwrap();
    assert_eq!((w.there("old1"), w.there("new")), (w.here("old1"), String::new()));
    let said = r.take_journal_warnings();
    assert!(said.len() == 1 && said[0].contains("wait for the next push"), "{said:?}");
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    w.accept();
    r.branch_ready("old2", Some("origin/main"), Some("Ready".into())).unwrap();
    assert_eq!(w.there("new"), id);
    assert_eq!(r.take_journal_warnings(), Vec::<String>::new());
}

#[test]
fn linked_worktrees_share_what_waits() {
    let w = world();
    let side = w.env.root.join("side");
    w.git(&["worktree", "add", "-q", "--detach", side.to_str().unwrap(), "origin/main"]);
    // all three opened before anything happens
    let (a, b, c) = (w.open(&w.app), w.open(&side), w.open(&side));
    let id = merged(&a, "new");
    w.refuse("refs/spruce/*");
    b.fetch().unwrap();
    assert_eq!(w.here("new"), id);
    assert_eq!(w.counts(&side), (1, 0, 0));
    let id = edit(&b, "new", "edited in the other worktree");
    a.fetch().unwrap();
    assert_eq!(w.here("new"), id);
    w.accept();
    c.fetch().unwrap();
    retry(&c).unwrap();
    assert_eq!(w.there("new"), id);
    // the first handle knows
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    let id = edit(&a, "new", "and once more");
    retry(&a).unwrap();
    assert_eq!(w.there("new"), id);
}

/// Tasks with their other files, marks with their commits, locks; one mark counts once.
#[test]
fn every_kind_of_record() {
    let w = world();
    let r = w.open(&w.app);
    let m = record(&r, "new", Status::Merged);
    let files = [("review.toml", "comment = []\n"), ("pr.toml", "body = \"text\"\n")];
    let files = files.map(|(n, t)| (n.to_string(), r.write_blob(t.as_bytes()).unwrap()));
    let c = meta::write_with(&r.git, &m, std::slice::from_ref(&m.head), "merged", &files).unwrap();
    r.update_local(&[RefUpdate { src: Some(c), dst: meta::meta_ref("new"), expect: None }]).unwrap();
    mark(&r, "prod");
    lock(&r, "logo.png");
    let mine = w.records(&w.app);
    assert_eq!(mine.len(), 6, "{mine:?}");
    w.refuse("refs/spruce/*|refs/marks/*");
    for _ in 0..2 {
        retry(&r).unwrap_err();
        r.fetch().unwrap();
        assert_eq!(w.records(&w.app), mine);
        assert_eq!(w.counts(&w.app), (3, 0, 0));
    }
    // a fetch for one task, and of one record
    r.branch_ready("old1", Some("origin/main"), Some("Ready".into())).unwrap_err();
    r.branch_ready("new", Some("origin/main"), Some("Ready".into())).unwrap_err();
    w.env.ok(&w.app, &["switch", "old1"]);
    w.env.ok(&w.app, &["status"]);
    assert_eq!(w.records(&w.app), mine);
    w.accept();
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!((w.records(&w.app), w.records(&w.remote)), (mine.clone(), mine.clone()));
    let (dir, mate) = w.mate();
    assert_eq!(w.records(&dir), mine);
    let file = |n: &str| w.env.git(&dir, &["show", &format!("{TASKS}new:{n}")]);
    assert_eq!((file("review.toml").as_str(), file("pr.toml").as_str()), ("comment = []", "body = \"text\""));
    assert_eq!((mate.marks().unwrap().len(), mate.locks().unwrap()[0].path.as_str()), (1, "logo.png"));
}

/// A mark's history and its commit go together or not at all, and what is refused holds nothing else up.
#[test]
fn a_mark_is_sent_whole_and_records_apart_from_each_other() {
    let w = world();
    let r = w.open(&w.app);
    mark(&r, "prod");
    let (one, two) = (merged(&r, "one"), merged(&r, "two"));
    r.fetch().unwrap();
    w.refuse(&format!("refs/marks/*|{TASKS}two"));
    assert_eq!(retry(&r).unwrap_err().slug, "remote_rejected");
    assert_eq!((w.there("one"), w.there("two")), (one, String::new()));
    assert!(!w.records(&w.remote).keys().any(|k| k.contains("marks")), "not half of it");
    assert_eq!(w.counts(&w.app), (2, 0, 0));
    w.accept();
    retry(&r).unwrap();
    assert_eq!(w.there("two"), two);
    assert_eq!(w.records(&w.remote), w.records(&w.app));
}

/// What `spruce init` and `clone` wrote up to 0.9.2.
const MIRRORS: [&str; 3] = [
    "+refs/spruce/branches/*:refs/spruce/branches/*",
    "+refs/spruce/marks/*:refs/spruce/marks/*",
    "+refs/marks/*:refs/marks/*",
];

#[test]
fn a_plain_git_fetch_does_not_touch_them() {
    let w = world();
    let r = w.open(&w.app);
    merged(&r, "new");
    mark(&r, "prod");
    let mine = w.records(&w.app);
    // as set up now
    w.git(&["fetch", "-q", "--prune"]);
    assert_eq!(w.records(&w.app), mine);
    // as an earlier version set it up, with refspecs of other tools: the first open is enough
    let others = ["+refs/notes/*:refs/notes/*", "+refs/spruce/journal/*:refs/spruce/remotes/origin/journal/*"];
    let specs = |w: &World| w.git(&["config", "--get-all", "remote.origin.fetch"]);
    let before = specs(&w);
    for s in MIRRORS.iter().chain(&others[..1]) {
        w.git(&["config", "--add", "remote.origin.fetch", s]);
    }
    w.open(&w.app);
    assert_eq!(specs(&w), format!("{before}\n{}", others[0]));
    assert!(before.contains(others[1]), "journals follow their own setting: {before}");
    w.git(&["fetch", "-q", "--prune"]);
    assert_eq!(w.records(&w.app), mine);
}

/// A fetch that fails confirms nothing; a process killed at any point leaves a state that is settled without a loss.
#[test]
fn interrupted_exchanges() {
    let w = world();
    let r = w.open(&w.app);
    let known = known_file(&w.app);
    // deleted there; the fetch that would tell fails after git has pruned its copy
    w.env.git(&w.remote, &["update-ref", "-d", &format!("{TASKS}old2")]);
    w.git(&["update-ref", "-d", "refs/spruce/remotes/origin/records/branches/old2"]);
    let new = merged(&r, "new");
    let away = w.env.root.join("away.git");
    std::fs::rename(&w.remote, &away).unwrap();
    let mine = w.records(&w.app);
    r.fetch().unwrap_err();
    retry(&r).unwrap_err();
    assert_eq!(w.records(&w.app), mine);
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    std::fs::rename(&away, &w.remote).unwrap();
    r.fetch().unwrap();
    assert_eq!((w.here("old2"), w.here("new")), (String::new(), new.clone()));

    // killed after the remote took it, before that was noted
    let before = std::fs::read(&known).unwrap();
    retry(&r).unwrap();
    std::fs::write(&known, &before).unwrap();
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    let again = edit(&w.open(&w.app), "new", "edited after that");
    r.fetch().unwrap();
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    retry(&r).unwrap();
    assert_eq!((w.here("new"), w.there("new")), (again.clone(), again.clone()));

    // killed after a newer version was taken over, before that was noted
    let (_, mate) = w.mate();
    let before = std::fs::read(&known).unwrap();
    let newer = edit(&mate, "new", "from the mate");
    retry(&mate).unwrap();
    r.fetch().unwrap();
    std::fs::write(&known, &before).unwrap();
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!((w.here("new"), w.there("new")), (newer.clone(), newer));
    assert_eq!(w.counts(&w.app), (0, 0, 0));

    // a version it cannot read: nothing is given up, nothing is sent that nobody accepted
    let id = edit(&r, "new", "waits");
    std::fs::write(&known, "{ half").unwrap();
    r.fetch().unwrap();
    assert_eq!(w.here("new"), id);
    assert_eq!(w.counts(&w.app), (1, 0, 0), "it was made from what the remote has");
}

fn known_file(dir: &Path) -> PathBuf {
    let mut files = std::fs::read_dir(dir.join(".git/spruce/records")).unwrap();
    files.next().unwrap().unwrap().path()
}

/// With submodules around git answers in another way.
#[test]
fn a_project_with_submodules() {
    let w = world();
    std::fs::write(w.app.join(".gitmodules"), "").unwrap();
    let r = w.open(&w.app);
    let (_, mate) = w.mate();
    delete(&mate, "old2");
    let theirs = edit(&mate, "old1", "theirs");
    retry(&mate).unwrap();
    let id = merged(&r, "new");
    r.fetch().unwrap();
    assert_eq!((w.here("new"), w.here("old1"), w.here("old2")), (id.clone(), theirs, String::new()));
    retry(&r).unwrap();
    assert_eq!(w.there("new"), id);
}

#[test]
fn one_remote_says_nothing_of_another() {
    let w = world();
    let r = w.open(&w.app);
    let id = merged(&r, "new");
    // a second one, with main only
    let second = w.env.root.join("second.git");
    w.env.git(&w.env.root, &["init", "-q", "--bare", "-b", "main", "second.git"]);
    w.git(&["remote", "add", "second", second.to_str().unwrap()]);
    w.git(&["push", "-q", "second", "origin/main:refs/heads/main"]);
    let mine = w.records(&w.app);
    let s = w.open_with(&w.app, |o| o.main = Some(Main::Remote("second/main".into())));
    s.fetch().unwrap();
    retry(&s).unwrap();
    assert_eq!(w.records(&w.app), mine, "what another remote never had was not deleted there");
    assert!(w.records(&second).is_empty(), "and nobody accepted it for that one");
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!(w.there("new"), id);
    // the same name for another repository
    w.git(&["remote", "set-url", "origin", second.to_str().unwrap()]);
    let waits = merged(&r, "later");
    r.fetch().unwrap();
    assert_eq!(w.records(&w.app).len(), mine.len() + 1);
    retry(&r).unwrap();
    let there = w.records(&second);
    assert_eq!(there.into_iter().collect::<Vec<_>>(), [(format!("{TASKS}later"), waits)]);
    assert_eq!(w.counts(&w.app), (0, 0, 3), "the others wait for a person");
}

/// Two clones that know the same records: what one side did alone reaches the other, in both directions.
#[test]
fn changes_of_one_side() {
    let w = world();
    let r = w.open(&w.app);
    let (dir, mate) = w.mate();
    delete(&mate, "old2");
    let theirs = edit(&mate, "old1", "theirs");
    let new = merged(&mate, "new");
    assert_eq!(w.counts(&dir), (3, 0, 0));
    retry(&mate).unwrap();
    assert_eq!(w.counts(&dir), (0, 0, 0));
    r.fetch().unwrap();
    assert_eq!((w.here("old1"), w.here("old2"), w.here("new")), (theirs, String::new(), new));
    // a deletion here goes there, and does not come back meanwhile
    delete(&r, "new");
    r.fetch().unwrap();
    assert_eq!((w.here("new"), w.counts(&w.app)), (String::new(), (1, 0, 0)));
    retry(&r).unwrap();
    assert_eq!(w.there("new"), "");
    mate.fetch().unwrap();
    assert_eq!(w.records(&dir), w.records(&w.app));
    // a ref lost without a word is not a deletion
    w.git(&["update-ref", "-d", &format!("{TASKS}old1")]);
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!(w.here("old1"), w.there("old1"));
    assert!(!w.there("old1").is_empty());
    // a record deleted before the remote ever had it leaves nothing to do
    merged(&r, "short");
    delete(&r, "short");
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    assert_eq!(r.take_journal_warnings(), Vec::<String>::new());
}

/// Both sides made the same change, or one knows the other's.
#[test]
fn equal_and_following_changes() {
    let w = world();
    let r = w.open(&w.app);
    let (_, mate) = w.mate();
    let id = edit(&r, "old1", "the same");
    // the remote has it without this clone knowing
    w.git(&["push", "-q", "origin", &format!("{id}:{TASKS}old1")]);
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    r.fetch().unwrap();
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    // the mate goes on from it, this clone too, one step behind
    edit(&r, "old1", "one");
    let one = w.here("old1");
    w.git(&["push", "-q", "origin", &format!("{one}:{TASKS}old1")]);
    mate.fetch().unwrap();
    let two = edit(&mate, "old1", "two");
    retry(&mate).unwrap();
    r.fetch().unwrap();
    assert_eq!((w.here("old1"), w.counts(&w.app)), (two, (0, 0, 0)));
    // both deleted it
    delete(&r, "old2");
    delete(&mate, "old2");
    retry(&mate).unwrap();
    r.fetch().unwrap();
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    assert_eq!(r.take_journal_warnings(), Vec::<String>::new());
}

/// What each side does to `old1`.
#[derive(Clone, Copy, PartialEq)]
enum Did {
    Edit,
    Delete,
}

/// A conflict: both versions are kept, over fetches and restarts, and neither goes anywhere by itself. Then a person
/// decides with `how`.
fn conflict(here: Did, there: Did, how: &[&str]) {
    let w = world();
    let r = w.open(&w.app);
    let (dir, mate) = w.mate();
    let act = |r: &Repo, what: Did, text: &str| match what {
        Did::Edit => edit(r, "old1", text),
        Did::Delete => {
            delete(r, "old1");
            String::new()
        }
    };
    let ours = act(&r, here, "ours");
    let theirs = act(&mate, there, "theirs");
    retry(&mate).unwrap();
    let other = merged(&r, "other");
    r.fetch().unwrap();
    let said = |id: &str| if id.is_empty() { "deleted".to_string() } else { id.to_string() };
    let warned = r.take_journal_warnings();
    assert_eq!(warned.len(), 1, "{warned:?}");
    for part in ["task old1", &format!("here {}", said(&ours)), &format!("there {}", said(&theirs))] {
        assert!(warned[0].contains(part), "{part}: {warned:?}");
    }
    let or_null = |id: &str| if id.is_empty() { Value::Null } else { json!(id) };
    let kept = |when: &str| {
        assert_eq!(w.here("old1"), ours, "{when}");
        let apart = "refs/spruce/remotes/origin/conflicts/branches/old1";
        assert_eq!(w.id(&w.app, apart), theirs, "{when}: reachable by a ref of its own");
        let v = w.left(&w.app);
        assert_eq!(v["conflicts"], 1, "{when}: {v:#}");
        let both = json!([{ "ref": format!("{TASKS}old1"), "here": or_null(&ours), "remote": or_null(&theirs) }]);
        assert_eq!(v["conflicted"], both, "{when}");
        assert_eq!(w.there("old1"), theirs, "{when}: the remote's was not overwritten");
    };
    kept("after the fetch");
    assert_eq!(w.counts(&w.app), (1, 1, 0));
    let line = w.text(&w.app, "status").into_iter().find(|l| l.contains("conflict")).unwrap();
    assert!(line.contains("task old1") && line.contains("deleted") == (here != there), "{line}");
    assert_eq!(w.text(&w.app, "doctor").iter().filter(|l| l.contains("task old1")).count(), 1);
    // again, in another process, with git's own cleaning, and with a push of everything else
    r.fetch().unwrap();
    w.env.ok(&w.app, &["log"]);
    w.git(&["gc", "-q", "--prune=now"]);
    retry(&w.open(&w.app)).unwrap();
    assert_eq!(w.there("other"), other);
    kept("after a push");
    assert_eq!(r.take_journal_warnings(), Vec::<String>::new(), "said once");
    // nor does a change of the task itself
    if here == Did::Edit {
        let e = r.branch_ready("old1", Some("origin/main"), Some("Ready".into())).unwrap_err();
        assert_eq!(e.slug, "record_conflict");
        kept("after a refused change");
    }

    let (code, v) = w.env.spruce(&w.app, &["records", "publish", "--yes"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (5, Some("records_diverged")), "{v:#}");
    let looked = w.env.ok(&w.app, &how[..2]);
    kept("after a look");
    assert!(looked["published"] != true && looked["discarded"] != true);
    w.env.ok(&w.app, how);
    let left = if how.contains(&"ours") { ours.clone() } else { theirs.clone() };
    assert_eq!((w.here("old1"), w.there("old1")), (left.clone(), left.clone()));
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    assert_eq!(w.git(&["for-each-ref", "refs/spruce/remotes/origin/conflicts"]), "");
    mate.fetch().unwrap();
    assert_eq!(w.id(&dir, &format!("{TASKS}old1")), left);
}

const OURS: [&str; 5] = ["records", "publish", "--yes", "--diverged", "ours"];
const THEIRS: [&str; 5] = ["records", "publish", "--yes", "--diverged", "theirs"];
const DISCARD: [&str; 3] = ["records", "discard", "--yes"];

#[test]
fn divergent_edits_ours() {
    conflict(Did::Edit, Did::Edit, &OURS);
}

#[test]
fn divergent_edits_theirs() {
    conflict(Did::Edit, Did::Edit, &THEIRS);
}

#[test]
fn an_edit_here_and_a_deletion_there_ours() {
    conflict(Did::Edit, Did::Delete, &OURS);
}

#[test]
fn an_edit_here_and_a_deletion_there_discarded() {
    conflict(Did::Edit, Did::Delete, &DISCARD);
}

#[test]
fn a_deletion_here_and_an_edit_there_ours() {
    conflict(Did::Delete, Did::Edit, &OURS);
}

#[test]
fn a_deletion_here_and_an_edit_there_theirs() {
    conflict(Did::Delete, Did::Edit, &THEIRS);
}

/// The remote moves between the fetch and the push.
#[test]
fn a_change_there_after_the_fetch_is_not_overwritten() {
    let w = world();
    let r = w.open(&w.app);
    let (_, mate) = w.mate();
    let ours = edit(&r, "old1", "ours");
    let same = merged(&r, "new");
    r.fetch().unwrap();
    let theirs = edit(&mate, "old1", "theirs");
    let other = merged(&mate, "new");
    assert_ne!(same, "");
    retry(&mate).unwrap();
    assert_eq!(retry(&r).unwrap_err().slug, "remote_moved");
    assert_eq!((w.there("old1"), w.here("old1")), (theirs, ours));
    assert_eq!(w.there("new"), other);
    r.fetch().unwrap();
    assert_eq!(w.counts(&w.app).1, if other == same { 1 } else { 2 });
}

/// Someone writes a newer version while the push of the one before is on its way: only what was sent counts as sent.
#[test]
fn an_edit_during_a_push_goes_on_waiting() {
    for with_other_updates in [false, true] {
        let w = world();
        let r = w.open(&w.app);
        let first = edit(&r, "old1", "first");
        let (reached, go) = (w.env.root.join("reached"), w.env.root.join("go"));
        // the push stops where git is about to send
        let wait = format!(
            "rm -f \"$0\"\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.01; done",
            reached.display(),
            go.display()
        );
        script(&w.app.join(".git/hooks/pre-push"), &wait);
        let second = std::thread::scope(|s| {
            let push = s.spawn(|| match with_other_updates {
                // the record itself is pushed by someone who builds on the version that waits
                true => r.branch_ready("old1", Some("origin/main"), None).map(|_| ()),
                false => retry(&r),
            });
            let start = std::time::Instant::now();
            while !reached.exists() {
                assert!(start.elapsed().as_secs() < 60, "the push never came to its hook");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let second = edit(&w.open(&w.app), "old1", "second");
            std::fs::write(&go, "").unwrap();
            push.join().unwrap().unwrap();
            second
        });
        assert_eq!(w.here("old1"), second);
        if with_other_updates {
            // two versions made from the first: neither knows the other
            assert_ne!(w.there("old1"), first);
            assert_eq!(w.counts(&w.app), (0, 1, 0));
            r.fetch().unwrap();
            assert_eq!((w.here("old1"), w.counts(&w.app)), (second, (0, 1, 0)));
            continue;
        }
        assert_eq!(w.there("old1"), first);
        assert_eq!(w.counts(&w.app), (1, 0, 0));
        r.fetch().unwrap();
        retry(&r).unwrap();
        assert_eq!((w.here("old1"), w.there("old1")), (second.clone(), second));
    }
}

/// What `Repo::push` was asked to send and the remote refused was never accepted here.
#[test]
fn a_refused_push_leaves_no_record() {
    let w = world();
    let r = w.open(&w.app);
    let before = (w.records(&w.app), w.records(&w.remote));
    let head = r.main_head().unwrap();
    let m = record(&r, "never", Status::Open);
    let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "start").unwrap();
    let ups = [
        RefUpdate { src: Some(head), dst: "refs/heads/never".into(), expect: None },
        RefUpdate { src: Some(c.clone()), dst: meta::meta_ref("never"), expect: None },
    ];
    // either of them is enough: they are one change
    for refs in ["refs/heads/never", "refs/spruce/*"] {
        w.refuse(refs);
        assert_eq!(r.push(&ups).unwrap_err().slug, "remote_rejected");
        let _ = r.branch_ready("old1", Some("origin/main"), Some("Ready".into()));
        assert_eq!(w.here("never"), "");
        assert_eq!(w.id(&w.remote, "refs/heads/never"), "");
        assert_eq!(w.counts(&w.app), (0, 0, 0));
    }
    assert_eq!(w.records(&w.app).keys().collect::<Vec<_>>(), before.0.keys().collect::<Vec<_>>());
    w.accept();
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert_eq!(w.there("never"), "", "nothing of it was kept for later");
    r.push(&ups).unwrap();
    assert_eq!((w.here("never"), w.there("never")), (c.clone(), c));
}

/// The numbers and lines of `status` and `doctor` through all of it.
#[test]
fn exact_counts() {
    let w = world();
    let r = w.open(&w.app);
    let (_, mate) = w.mate();
    let nothing =
        json!({ "mode": "remote", "reason": null, "pending": 0, "conflicts": 0, "held": 0, "conflicted": [] });
    assert_eq!(w.left(&w.app), nothing);
    assert_eq!(w.text(&w.app, "status"), Vec::<String>::new());
    let doctor = |w: &World| w.env.ok(&w.app, &["doctor"])["records"].clone();
    assert_eq!(doctor(&w), nothing);

    merged(&r, "new");
    mark(&r, "prod");
    let pending = |n: u64| {
        let mut v = nothing.clone();
        v["pending"] = json!(n);
        v
    };
    let line = |n: u64| format!("{n} record(s) not on origin yet: the next push takes them along (spruce push)");
    let both = |v: Value, lines: &[String], when: &str| {
        assert_eq!((w.left(&w.app), doctor(&w)), (v.clone(), v), "{when}");
        assert_eq!((w.text(&w.app, "status"), w.text(&w.app, "doctor")), (lines.to_vec(), lines.to_vec()), "{when}");
    };
    both(pending(2), &[line(2)], "accepted");
    w.refuse("refs/spruce/*|refs/marks/*");
    retry(&r).unwrap_err();
    both(pending(2), &[line(2)], "refused");
    r.fetch().unwrap();
    both(pending(2), &[line(2)], "fetched");
    w.accept();

    let ours = edit(&r, "old1", "ours");
    both(pending(3), &[line(3)], "an edit more");
    let theirs = edit(&mate, "old1", "theirs");
    retry(&mate).unwrap();
    r.fetch().unwrap();
    let mut v = pending(2);
    v["conflicts"] = json!(1);
    v["conflicted"] = json!([{ "ref": format!("{TASKS}old1"), "here": ours, "remote": theirs }]);
    let conflict = format!(
        "record conflict: task old1 is {} here and {} on origin; neither is sent (what to do: spruce records)",
        spruce_vcs_core::util::short(&ours),
        spruce_vcs_core::util::short(&theirs)
    );
    both(v.clone(), &[line(2), conflict.clone()], "a conflict");
    retry(&r).unwrap();
    v["pending"] = json!(0);
    both(v, &[conflict], "the others are delivered");
    w.env.ok(&w.app, &OURS);
    both(nothing.clone(), &[], "decided");
    assert_eq!(w.records(&w.app), w.records(&w.remote));
}

/// A clone from before: it has records and nothing says what the remote had.
#[test]
fn a_clone_of_an_older_version() {
    let w = world();
    let r = w.open(&w.app);
    for n in ["ahead", "behind", "both"] {
        w.published(n);
    }
    let (_, mate) = w.mate();
    let behind = edit(&mate, "behind", "theirs");
    edit(&mate, "both", "theirs");
    retry(&mate).unwrap();
    // some never reached the remote, or were deleted there: nobody can tell
    let (gone, never) = (w.here("old2"), merged(&r, "never"));
    w.env.git(&w.remote, &["update-ref", "-d", &format!("{TASKS}old2")]);
    let (ahead, both) = (edit(&r, "ahead", "ours"), edit(&r, "both", "ours"));
    std::fs::remove_dir_all(w.app.join(".git/spruce/records")).unwrap();
    w.git(&["pack-refs", "--all"]);

    r.fetch().unwrap();
    let here = |n: &str| w.here(n);
    assert_eq!((here("old2"), here("never")), (gone.clone(), never.clone()), "kept");
    assert_eq!((here("ahead"), here("behind"), here("both")), (ahead.clone(), behind, both.clone()));
    assert_eq!(w.counts(&w.app), (1, 1, 2));
    retry(&r).unwrap();
    r.fetch().unwrap();
    assert_eq!(w.there("ahead"), ahead);
    assert_eq!((w.there("old2"), w.there("never")), (String::new(), String::new()), "not taken for unsent");
    assert_eq!(w.counts(&w.app), (0, 1, 2));
    let line = "2 record(s) only in this clone, not sent by themselves (what to do: spruce records)";
    assert!(w.text(&w.app, "status").iter().any(|l| l == line));
    // accepted again, one of them goes
    let never = edit(&r, "never", "said again");
    assert_eq!(w.counts(&w.app), (1, 1, 1));
    retry(&r).unwrap();
    assert_eq!(w.there("never"), never);
    // a person publishes the rest
    let v = w.env.ok(&w.app, &OURS);
    assert_eq!(v["publish"].as_array().unwrap().len(), 2, "{v:#}");
    assert_eq!((w.there("old2"), w.there("both")), (gone, both));
    assert_eq!(w.records(&w.app), w.records(&w.remote));
}

/// Records nobody asked to publish: kept by every fetch, sent by no push of something else.
#[test]
fn records_kept_here_on_purpose() {
    let w = world();
    let r = w.open(&w.app);
    for n in ["mine", "wanted"] {
        w.git(&["branch", n, "origin/main"]);
        r.branch_adopt(Adopt { name: n.into(), description: n.into(), ..Adopt::default() }).unwrap();
    }
    let l = w.open_with(&w.app, |o| o.local_records = true);
    let program = merged(&l, "program");
    let shared = edit(&l, "old1", "a program's own");
    edit(&r, "mine", "edited, still nobody's business");
    let mine = w.records(&w.app);
    for _ in 0..2 {
        r.fetch().unwrap();
        retry(&r).unwrap();
        r.branch_ready("old2", Some("origin/main"), Some("Ready".into())).unwrap();
        w.env.ok(&w.app, &["log"]);
        assert_eq!(w.counts(&w.app), (0, 0, 4));
    }
    let now = w.records(&w.app);
    assert_eq!(now.len(), mine.len());
    assert!(now.iter().all(|(n, id)| n.ends_with("old2") || mine[n] == *id));
    for n in ["mine", "wanted", "program"] {
        assert_eq!(w.there(n), "", "{n}");
    }
    assert_eq!((w.here("program"), w.here("old1")), (program, shared.clone()));
    assert_ne!(w.there("old1"), shared);
    // what pushes this very record publishes it
    w.env.ok(&w.app, &["switch", "wanted"]);
    w.env.ok(&w.app, &["push"]);
    assert_eq!(w.there("wanted"), w.here("wanted"));
    assert_eq!(w.counts(&w.app), (0, 0, 3));
    // the rest is shown, then dropped
    let v = w.env.ok(&w.app, &["records", "discard"]);
    assert_eq!(v["discard"].as_array().unwrap().len(), 3, "{v:#}");
    w.env.ok(&w.app, &DISCARD);
    assert_eq!((w.here("mine"), w.here("program")), (String::new(), String::new()));
    assert_eq!(w.records(&w.app), w.records(&w.remote));
    assert_eq!(w.counts(&w.app), (0, 0, 0));
}

/// `records = "local"` does as before, and what waited goes with `publish`.
#[test]
fn local_records_and_back() {
    let w = world();
    let r = w.open(&w.app);
    merged(&r, "new");
    delete(&r, "old2");
    let there = w.records(&w.remote);
    w.config(&w.app, "records = \"local\"");
    w.env.ok(&w.app, &["log"]);
    let v = w.left(&w.app);
    assert_eq!((&v["mode"], &v["reason"], &v["pending"]), (&json!("local"), &json!("config"), &json!(0)));
    // the handle from before follows
    r.fetch().unwrap();
    retry(&r).unwrap();
    assert!(r.local_records());
    edit(&r, "old1", "local");
    assert_eq!(w.records(&w.remote), there);
    w.config(&w.app, "");
    assert_eq!(w.left(&w.app)["reason"], "not_published");
    w.env.ok(&w.app, &["log"]);
    assert_eq!(w.records(&w.remote), there);
    w.env.ok(&w.app, &["records", "publish", "--yes"]);
    r.fetch().unwrap();
    assert!(!r.local_records());
    assert_eq!(w.records(&w.app), w.records(&w.remote));
    assert_eq!((w.here("new").is_empty(), w.here("old2").is_empty()), (false, false), "it deletes nothing there");
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    // shared again: a change is accepted and sent
    let id = edit(&r, "old1", "shared");
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    retry(&r).unwrap();
    assert_eq!(w.there("old1"), id);
}

/// A remote that lost what it is known to have had; what it never had says nothing of that.
#[test]
fn a_mass_loss_counts_confirmed_records_only() {
    let w = world();
    let r = w.open(&w.app);
    let gone = |names: &[&str]| {
        for n in names {
            w.env.git(&w.remote, &["update-ref", "-d", &format!("{TASKS}{n}")]);
        }
    };
    // one of two confirmed records went: ordinary, with any number of others the remote never had
    let new: Vec<String> = (0..12).map(|i| merged(&r, &format!("new{i}"))).collect();
    gone(&["old1"]);
    r.fetch().unwrap();
    assert_eq!((w.here("old1"), w.counts(&w.app)), (String::new(), (12, 0, 0)));
    gone(&["old2"]);
    r.fetch().unwrap();
    assert_eq!((w.here("old2"), w.counts(&w.app)), (String::new(), (12, 0, 0)), "the last one too");
    assert_eq!(r.take_journal_warnings(), Vec::<String>::new());
    // now it has twelve, and loses them all; one more waits
    retry(&r).unwrap();
    assert_eq!(w.there("new3"), new[3]);
    let more = merged(&r, "more");
    gone(&(0..12).map(|i| format!("new{i}")).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>());
    let mine = w.records(&w.app);
    r.fetch().unwrap();
    assert_eq!(w.records(&w.app), mine);
    let said = r.take_journal_warnings();
    assert!(said.len() == 1 && said[0].contains("no longer has 12 of the 12 records"), "{said:?}");
    assert_eq!(w.left(&w.app)["reason"], "remote_emptied");
    retry(&r).unwrap();
    assert!(w.records(&w.remote).is_empty(), "nothing is put back, or sent, by itself");
    assert_eq!(w.here("more"), more);
    w.env.ok(&w.app, &["records", "publish", "--yes"]);
    assert_eq!(w.records(&w.remote), mine);
}

/// Several processes' worth of writers and fetches at once: none loses another's record.
#[test]
fn writers_and_fetches_at_the_same_time() {
    let w = world();
    let names: Vec<String> = (0..4).flat_map(|t| (0..6).map(move |i| format!("t{t}-{i}"))).collect();
    std::thread::scope(|s| {
        for t in 0..4 {
            let (w, names) = (&w, &names);
            s.spawn(move || {
                let r = w.open(&w.app);
                for n in names.iter().filter(|n| n.starts_with(&format!("t{t}-"))) {
                    merged(&r, n);
                }
            });
            s.spawn(move || {
                let r = w.open(&w.app);
                for _ in 0..4 {
                    r.fetch().unwrap();
                    let _ = retry(&r); // (two may send the same one)
                }
            });
        }
    });
    let r = w.open(&w.app);
    r.fetch().unwrap();
    retry(&r).unwrap();
    for n in &names {
        assert_eq!(r.branch(n).unwrap().status, Status::Merged, "{n}");
    }
    assert_eq!(w.records(&w.app), w.records(&w.remote));
    assert_eq!(w.counts(&w.app), (0, 0, 0));
}

/// The changelog tells CM when it may forget its own list of unsent records: the calls it names are the ones the tests
/// above deliver with, and they do what it says.
#[test]
fn the_changelog_says_what_cm_can_rely_on() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../CHANGELOG.md");
    let text = std::fs::read_to_string(file).unwrap();
    let at = text.find("unsent records").expect("the entry");
    let part = &text[at..];
    let part = &part[part.find("**What CM changes").expect("its paragraph")..];
    let part: String = part[..part.find("\n## ").unwrap()].split_whitespace().collect::<Vec<_>>().join(" ");
    for said in [
        "`Repo::update_local`",
        "`Repo::fetch`",
        "`Repo::push(&[])`",
        "`Repo::records_left`",
        "`git push`",
        "waiting list",
    ] {
        assert!(part.contains(said), "{said}: {part}");
    }
    let w = world();
    let r = w.open(&w.app);
    // accepted: from here on the program may forget it
    let id = merged(&r, "new");
    drop(r);
    w.refuse("refs/spruce/*");
    let r = w.open(&w.app);
    r.fetch().unwrap();
    assert!(retry(&r).is_err());
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    w.accept();
    r.fetch().unwrap();
    r.push(&[]).unwrap();
    assert_eq!(w.counts(&w.app), (0, 0, 0));
    assert_eq!(w.there("new"), id);
    // a plain `git push` delivers what it names; spruce learns of it with the next fetch
    let id = edit(&r, "new", "by hand");
    w.git(&["push", "-q", "origin", &format!("{id}:{TASKS}new")]);
    assert_eq!(w.counts(&w.app), (1, 0, 0));
    r.fetch().unwrap();
    assert_eq!(w.counts(&w.app), (0, 0, 0));
}
