//! The merge policy through the library: what `branch_merge`, `merge_in` and `merge_stack` ask of the commit they land
//! (ready, no standing change request, enough approvals), what an override lets past and what it leaves in the record,
//! and what a program that lands without spruce (CM's train) has to ask itself.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::ops::{autopull, branch, merge, setup, work};
use spruce_vcs_core::policy::{self, BlockerKind};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::review::{self, Comment, Review, Verdict};
use spruce_vcs_core::{
    Adopt, Blocker, Error, Identity, Main, MergeError, MergeOpts, Merged, Options, Repo, locks, oplog, safe,
};
use std::path::{Path, PathBuf};
use std::process::Command;

const NOT_READY: BlockerKind = BlockerKind::NotReady;
const CHANGES: BlockerKind = BlockerKind::ChangesRequested;
const APPROVALS: BlockerKind = BlockerKind::MissingApprovals;

fn isolated() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into_iter()
    .chain([("PATH".to_string(), github::path_with_gh())])
    .collect()
}

fn opts(who: &str) -> Options {
    let email = format!("{}@example.com", who.to_lowercase());
    Options {
        identity: Some(Identity { name: who.into(), email, signing_key: None }),
        git_env: isolated(),
        ..Options::default()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Else")
        .env("GIT_AUTHOR_EMAIL", "else@example.com")
        .env("GIT_COMMITTER_NAME", "Else")
        .env("GIT_COMMITTER_EMAIL", "else@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn config(required: &str) -> String {
    let c = DEFAULT_CONFIG.replace("required_approvals = 0 ", &format!("required_approvals = {required} "));
    assert!(required == "0" || c != DEFAULT_CONFIG, "the example names the key");
    c
}

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    dir: PathBuf,
    remote: PathBuf,
    safe: bool,
}

impl World {
    /// A repository with a remote; `required` approvals in its config.
    fn new(required: u64) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (dir, remote) = (root.join("work"), root.join("remote.git"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        setup::init(dir.clone(), None, Some(remote.clone()), &config(&required.to_string()), opts("Dev")).unwrap();
        github::make_private(&dir);
        World { _tmp: tmp, root, dir, remote, safe: false }
    }

    fn safe(mut self, on: bool) -> World {
        self.safe = on;
        self
    }

    fn open(&self, dir: &Path, who: &str) -> Repo {
        Repo::open(dir, if self.safe { opts(who).safe() } else { opts(who) }).unwrap()
    }

    fn by(&self, who: &str) -> Repo {
        self.open(&self.dir, who)
    }

    fn dev(&self) -> Repo {
        self.by("Dev")
    }

    /// A task with one commit, pushed, not marked ready; `on`: stacked on that branch.
    fn task_on(&self, name: &str, on: Option<&str>) -> String {
        let r = self.dev();
        let words = format!("Task {name}");
        match on {
            None => branch::start(&r, vec![words], Some(name.into()), false, None).unwrap(),
            Some(p) => branch::start_on(&r, &words, Some(name.into()), false, None, Some(p.into())).unwrap(),
        };
        self.push(&format!("{name}.txt"), "1\n")
    }

    fn task(&self, name: &str) -> String {
        self.task_on(name, None)
    }

    /// Commit `file` on the current branch and push it; the new head.
    fn push(&self, file: &str, text: &str) -> String {
        let r = self.dev();
        std::fs::write(self.dir.join(file), text).unwrap();
        work::commit(&r, vec![], true, false).unwrap();
        r.head().unwrap()
    }

    /// The current branch marked ready, as `spruce ready` does it.
    fn ready(&self) -> Vec<String> {
        branch::ready(&self.dev(), false).unwrap().next
    }

    fn review(&self, who: &str, name: &str, verdict: Verdict) {
        review::add(&self.by(who), name, verdict, "words").unwrap();
    }

    fn switch(&self, name: &str) {
        branch::switch(&self.dev(), Some(name.into()), false).unwrap();
    }

    fn detach(&self) {
        branch::switch(&self.dev(), None, true).unwrap();
    }

    fn land(&self, name: &str) -> Result<Merged, MergeError> {
        self.dev().branch_merge(name, &MergeOpts::default())
    }

    fn land_over(&self, name: &str, reason: &str) -> Result<Merged, MergeError> {
        self.dev().branch_merge(name, &over(reason))
    }

    /// Every ref of the clone and of the remote but the tracking ones (a refusal may have fetched).
    fn refs(&self) -> Vec<String> {
        let of = |d: &Path| git(d, &["for-each-ref", "--format=%(refname) %(objectname)"]);
        let all = of(&self.dir) + "\n--\n" + &of(&self.remote);
        all.lines().filter(|l| !l.starts_with("refs/remotes/")).map(String::from).collect()
    }

    /// `f` is refused by the policy for exactly `kinds`, and moves no ref.
    fn refused<T: std::fmt::Debug>(
        &self,
        kinds: &[BlockerKind],
        f: impl FnOnce() -> Result<T, MergeError>,
    ) -> Vec<Blocker> {
        let before = self.refs();
        let found = blocked(f());
        assert_eq!(found.iter().map(|b| b.kind).collect::<Vec<_>>(), kinds, "{found:#?}");
        assert_eq!(self.refs(), before, "a refusal moves nothing");
        found
    }

    fn main(&self) -> String {
        git(&self.remote, &["rev-parse", "main"])
    }

    fn record(&self, name: &str) -> BranchMeta {
        meta::read(&self.dev().git, name).unwrap().unwrap().0
    }

    fn personal(&self, text: &str) {
        let p = self.dir.join(".git/spruce/config.toml");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn over(reason: &str) -> MergeOpts {
    MergeOpts { override_reason: Some(reason.into()), ..MergeOpts::default() }
}

fn blocked<T: std::fmt::Debug>(r: Result<T, MergeError>) -> Vec<Blocker> {
    match r.unwrap_err() {
        MergeError::Policy { blockers } => blockers,
        e => panic!("another refusal: {e:?}"),
    }
}

/// `r` was refused with this slug.
fn slug<T: std::fmt::Debug>(r: Result<T, MergeError>) -> String {
    r.unwrap_err().slug().to_string()
}

fn said(author: &str, verdict: Verdict, head: &str, time: &str) -> Comment {
    Comment { time: time.into(), author: author.into(), verdict, head: head.into(), text: String::new() }
}

// ---- readiness

#[test]
fn a_branch_nobody_marked_ready_does_not_land() {
    let w = World::new(0);
    let head = w.task("t1");
    let b = w.refused(&[NOT_READY], || w.land("t1")).remove(0);
    assert_eq!((b.branch.as_str(), b.head.as_str(), b.ready_head), ("t1", head.as_str(), None));
    assert_eq!((b.approvals, b.required_approvals), (0, 0));
    assert_eq!(b.next, ["spruce ready   # on t1"]);
    // a preview is refused just the same, and so is what the CLI calls, with exit code 9
    w.refused(&[NOT_READY], || w.dev().branch_merge("t1", &MergeOpts { dry_run: true, ..MergeOpts::default() }));
    let e = merge::merge_in(&w.dev(), "t1".into(), &MergeOpts::default()).map(|o| o.data).unwrap_err();
    assert_eq!((e.slug.as_str(), e.code()), (policy::SLUG, 9));
    assert_eq!(e.data["blockers"][0]["kind"], "not_ready", "{}", e.data);
    // ready: it lands, with no more asked by default
    assert_eq!(w.ready(), ["spruce merge t1   # usually done by a human"]);
    let r = w.land("t1").unwrap();
    assert!(r.ready && r.policy_override.is_none());
    assert_eq!(w.main(), r.commit.unwrap());
    assert_eq!(w.record("t1").status, Status::Merged);
}

#[test]
fn ready_is_for_one_head() {
    let w = World::new(0);
    let old = w.task("t1");
    w.ready();
    // pushed after it was marked ready
    let new = w.push("t1.txt", "2\n");
    let b = w.refused(&[NOT_READY], || w.land("t1")).remove(0);
    assert_eq!((b.head.as_str(), b.ready_head.as_deref()), (new.as_str(), Some(old.as_str())));
    assert!(b.message.contains("was marked ready at"), "{}", b.message);
    // pushed by someone with plain git, which this clone has not seen: every landing looks after its fetch
    w.ready();
    let other = w.root.join("other");
    git(&w.root, &["clone", "-q", "-b", "t1", w.remote.to_str().unwrap(), "other"]);
    std::fs::write(other.join("more.txt"), "x\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "more"]);
    git(&other, &["push", "-q", "origin", "HEAD:t1"]);
    git(&w.dir, &["switch", "-q", "--detach"]);
    let b = w.refused(&[NOT_READY], || w.land("t1")).remove(0);
    assert_eq!(b.head, git(&other, &["rev-parse", "HEAD"]));
}

#[test]
fn an_explicit_head_is_the_one_asked_about() {
    let w = World::new(1);
    let old = w.task("t1");
    w.ready();
    w.review("Ann", "t1", Verdict::Approve);
    let new = w.push("t1.txt", "2\n");
    let at = |h: &str| MergeOpts { head: Some(h.into()), ..MergeOpts::default() };
    w.refused(&[NOT_READY, APPROVALS], || w.dev().branch_merge("t1", &at(&new)));
    // what is ready and approved may land, though the branch went on
    let r = w.dev().branch_merge("t1", &at(&old)).unwrap();
    assert_eq!((r.head.as_str(), r.ready), (old.as_str(), true));
}

#[test]
fn a_local_landing_is_asked_the_same() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = train_world(tmp.path(), &["task"]);
    let local = || MergeOpts { local_only: true, ..MergeOpts::default() };
    let main = git(&work, &["rev-parse", "main"]);
    let (ready_at, record) =
        (git(&work, &["rev-parse", "task"]), git(&work, &["rev-parse", "refs/spruce/branches/task"]));
    let b = blocked(repo.branch_merge("task", &local())).remove(0);
    assert_eq!((b.kind, b.head.as_str()), (NOT_READY, ready_at.as_str()));
    assert_eq!(git(&work, &["rev-parse", "main", "refs/spruce/branches/task"]), format!("{main}\n{record}"));
    repo.branch_ready("task", Some(&ready_at), None).unwrap();
    // a head only this clone has, and one given by name
    git(&work, &["switch", "-q", "task"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "more"]);
    git(&work, &["switch", "-q", "--detach", "main"]);
    let moved = git(&work, &["rev-parse", "task"]);
    assert_eq!(blocked(repo.branch_merge("task", &MergeOpts { head: Some(moved.clone()), ..local() }))[0].head, moved);
    let r = repo.branch_merge("task", &MergeOpts { head: Some(ready_at.clone()), ..local() }).unwrap();
    assert_eq!((r.head, r.commit.unwrap()), (ready_at, git(&work, &["rev-parse", "main"])));
}

// ---- verdicts

#[test]
fn a_change_request_stands_until_an_approval_or_a_new_head() {
    let w = World::new(0);
    w.task("t1");
    w.ready();
    w.review("Ann", "t1", Verdict::RequestChanges);
    let b = w.refused(&[NOT_READY, CHANGES], || w.land("t1"));
    assert_eq!(b[1].message, format!("Ann requested changes on t1 at {}", &b[1].head[..10]));
    assert_eq!(b[1].next, ["spruce review t1", "spruce finish   # on t1, after the fixes"]);
    // neither ready, however often, nor a comment, whoever writes it, ends it
    for _ in 0..2 {
        assert_eq!(w.ready()[0], "spruce review t1");
        w.review("Ann", "t1", Verdict::Comment);
        w.review("Dev", "t1", Verdict::Comment);
        w.refused(&[CHANGES], || w.land("t1"));
    }
    let m = w.record("t1");
    assert!(review::changes_requested(&w.dev(), &m), "the review says the same");
    // status and what is shown of the branch say the same
    let st = work::status(&w.dev()).unwrap();
    assert_eq!(st.data["changes_requested"].as_array().unwrap().len(), 5, "{}", st.data);
    assert!(!st.next.iter().any(|n| n.starts_with("spruce merge")), "{:?}", st.next);
    // a later approval clears it, also someone else's; the branch is still ready
    w.review("Bob", "t1", Verdict::Approve);
    assert!(!review::changes_requested(&w.dev(), &m));
    w.land("t1").unwrap();
}

#[test]
fn a_new_head_ends_a_change_request_and_wants_ready_again() {
    let w = World::new(0);
    w.task("t1");
    w.ready();
    w.review("Ann", "t1", Verdict::RequestChanges);
    w.ready();
    w.push("t1.txt", "2\n");
    w.refused(&[NOT_READY], || w.land("t1"));
    w.ready();
    w.land("t1").unwrap();
}

#[test]
fn a_change_request_after_an_approval_blocks_again() {
    let w = World::new(1);
    w.task("t1");
    w.ready();
    w.review("Ann", "t1", Verdict::Approve);
    w.review("Ann", "t1", Verdict::RequestChanges);
    w.ready();
    // Ann's approval is gone with it
    w.refused(&[CHANGES, APPROVALS], || w.land("t1"));
    w.review("Ann", "t1", Verdict::Approve);
    w.land("t1").unwrap();
}

#[test]
fn thresholds_count_people_not_verdicts() {
    for required in [1, 2] {
        let w = World::new(required);
        w.task("t1");
        assert_eq!(w.ready(), ["spruce review t1 --approve   # by a reviewer"]);
        let b = w.refused(&[APPROVALS], || w.land("t1")).remove(0);
        assert_eq!((b.approvals, b.required_approvals), (0, required));
        assert_eq!(b.next, ["spruce review t1 --approve   # by a reviewer"]);
        // the same reviewer twice, and a comment after it, is one approval
        w.review("Ann", "t1", Verdict::Approve);
        w.review("Ann", "t1", Verdict::Approve);
        w.review("Ann", "t1", Verdict::Comment);
        if required == 2 {
            let b = w.refused(&[APPROVALS], || w.land("t1")).remove(0);
            assert_eq!((b.approvals, b.required_approvals), (1, 2));
            w.review("Bob", "t1", Verdict::Approve);
        }
        w.land("t1").unwrap();
    }
}

#[test]
fn an_approval_is_for_the_head_it_was_given_at() {
    let w = World::new(1);
    w.task("t1");
    w.review("Ann", "t1", Verdict::Approve);
    w.push("t1.txt", "2\n");
    w.ready();
    w.refused(&[APPROVALS], || w.land("t1"));
    w.review("Ann", "t1", Verdict::Approve);
    w.land("t1").unwrap();
}

#[test]
fn verdicts_are_counted_by_their_author_and_order() {
    let (h, other) = ("a".repeat(40), "b".repeat(40));
    let (ok, no, words) = (Verdict::Approve, Verdict::RequestChanges, Verdict::Comment);
    let t = |n: u32| format!("2026-12-01T10:{n:02}:00.000Z");
    let review = |list: &[(&str, Verdict, &str, u32)]| Review {
        comments: list.iter().map(|(a, v, head, n)| said(a, *v, head, &t(*n))).collect(),
        ..Review::default()
    };
    let stands = |r: &Review| r.standing_request(&h).map(|c| c.author.clone());
    // the last verdict of each author; what was said of another head does not count
    let r = review(&[("Ann", ok, &h, 1), ("Bob", ok, &other, 2), ("Cid", no, &h, 3), ("Dan", ok, &h, 4)]);
    assert_eq!((r.approvals(&h), r.approvals(&other), stands(&r)), (2, 1, None));
    let r = review(&[("Ann", ok, &h, 1), ("Ann", no, &h, 2), ("Bob", ok, &h, 3), ("Ann", words, &h, 4)]);
    assert_eq!((r.approvals(&h), stands(&r)), (1, None));
    // records made here go by their order: the clocks of two machines may differ
    let r = review(&[("Ann", no, &h, 9), ("Bob", ok, &h, 1)]);
    assert_eq!(stands(&r), None);
    // a pull request's review goes by its time: a sync appends it when it sees it
    let r = review(&[("Ann", no, &h, 5), ("github:@rev", ok, &h, 3)]);
    assert_eq!((r.approvals(&h), stands(&r)), (1, Some("Ann".into())), "an old approval clears nothing");
    let r = review(&[("Ann", no, &h, 5), ("github:@rev", ok, &h, 7)]);
    assert_eq!((r.approvals(&h), stands(&r)), (1, None));
    let r = review(&[("github:@rev", ok, &h, 3), ("github:@rev", no, &h, 6), ("github:@two", ok, &h, 4)]);
    assert_eq!((r.approvals(&h), stands(&r)), (1, Some("github:@rev".into())));
}

#[test]
fn an_automatic_pull_does_not_end_a_change_request() {
    let w = World::new(0);
    w.task("t2");
    w.ready();
    w.review("Ann", "t2", Verdict::RequestChanges);
    w.ready();
    // t2 stays checked out in a worktree of its own while t1 lands and is pulled into it
    git(&w.dir, &["switch", "-q", "--detach", "origin/main"]);
    let side = w.root.join("side");
    git(&w.dir, &["worktree", "add", "-q", side.to_str().unwrap(), "t2"]);
    w.task("t1");
    w.ready();
    let r = w.land("t1").unwrap();
    assert_eq!(r.auto_pull["updated"][0]["branch"], "t2", "{}", r.auto_pull);
    let b = w.refused(&[NOT_READY], || w.land("t2")).remove(0);
    assert_ne!(b.ready_head.as_ref(), Some(&b.head));
    // a turn of an agent that takes in main keeps ready where nobody asked for changes
    let _ = autopull::publish_turn(&w.open(&side, "Dev"));
}

// ---- several blockers, displays

#[test]
fn every_blocker_is_named_with_its_own_hint() {
    let w = World::new(2);
    let head = w.task("t1");
    w.review("Ann", "t1", Verdict::Approve);
    w.review("Bob", "t1", Verdict::RequestChanges);
    let found = w.refused(&[NOT_READY, CHANGES, APPROVALS], || w.land("t1"));
    assert!(found.iter().all(|b| b.head == head && b.approvals == 1 && b.required_approvals == 2), "{found:#?}");
    let e = merge::merge_in(&w.dev(), "t1".into(), &MergeOpts::default()).map(|o| o.data).unwrap_err();
    assert_eq!(
        e.next,
        [
            "spruce ready   # on t1",
            "spruce review t1",
            "spruce finish   # on t1, after the fixes",
            "spruce review t1 --approve   # by a reviewer"
        ]
    );
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), found, "asked without a landing");
    let kinds: Vec<&str> = found.iter().map(|b| b.kind.as_str()).collect();
    assert_eq!(kinds, ["not_ready", "changes_requested", "missing_approvals"]);
    let json = serde_json::to_value(&found[2]).unwrap();
    let mut keys: Vec<&String> = json.as_object().unwrap().keys().collect();
    keys.sort();
    let want = ["approvals", "branch", "head", "kind", "message", "next", "ready_head", "required_approvals"];
    assert_eq!(keys, want);
}

#[test]
fn asking_about_what_is_not_there() {
    let w = World::new(0);
    w.task("t1");
    assert_eq!(w.dev().merge_blockers("nope", None).unwrap_err().slug, "unknown_branch");
    assert_eq!(w.dev().merge_blockers("t1", Some("nope")).unwrap_err().slug, "unknown_commit");
}

// ---- config

#[test]
fn the_threshold_must_be_a_whole_number() {
    for bad in ["-1", "1.5", "\"1\"", "true", "[1]"] {
        let w = World::new(0);
        w.task("t1");
        w.ready();
        let file = w.dir.join(".spruce/config.toml");
        let good = std::fs::read_to_string(&file).unwrap();
        let refused = |what: &str| {
            let e: Error = Repo::open(&w.dir, opts("Dev")).err().unwrap_or_else(|| panic!("{bad} in {what}"));
            assert_eq!((e.slug.as_str(), e.code()), ("bad_merge_policy", 2), "{bad}: {}", e.message);
            assert!(e.message.contains("required_approvals"), "{}", e.message);
        };
        std::fs::write(&file, config(bad)).unwrap();
        refused("the repository's config");
        std::fs::write(&file, good).unwrap();
        w.personal(&format!("[merge]\nrequired_approvals = {bad}\n"));
        refused("the personal config");
    }
}

#[test]
fn a_personal_config_can_only_raise_the_threshold() {
    let w = World::new(1);
    w.task("t1");
    w.ready();
    w.personal("[merge]\nrequired_approvals = 0\n");
    assert_eq!(w.refused(&[APPROVALS], || w.land("t1"))[0].required_approvals, 1);
    w.personal("[merge]\nrequired_approvals = 3\n");
    assert_eq!(w.refused(&[APPROVALS], || w.land("t1"))[0].required_approvals, 3);
    // a personal file about something else leaves it as it is
    w.personal("[merge]\nstructural = \"off\"\n");
    assert_eq!(w.refused(&[APPROVALS], || w.land("t1"))[0].required_approvals, 1);
}

#[test]
fn a_branch_does_not_land_by_a_threshold_it_lowers_itself() {
    let w = World::new(1);
    w.task("t1");
    w.push(".spruce/config.toml", &config("0"));
    w.ready();
    assert_eq!(w.dev().config.merge.required_approvals, 0, "its work tree says so");
    assert_eq!(w.refused(&[APPROVALS], || w.land("t1"))[0].required_approvals, 1);
    w.review("Ann", "t1", Verdict::Approve);
    w.land("t1").unwrap();
    // from then on it is main's
    w.detach();
    w.task("t2");
    w.ready();
    w.land("t2").unwrap();
}

#[test]
fn configs_and_records_from_before_go_on_working() {
    let w = World::new(0);
    w.task("t1");
    // a config that has never heard of it, also with a [merge] of its own
    let old: String =
        config("0").lines().filter(|l| !l.contains("required_approvals")).map(|l| format!("{l}\n")).collect();
    assert!(old.contains("[merge]"));
    w.push(".spruce/config.toml", &old);
    assert_eq!(w.dev().config.merge.required_approvals, 0);
    w.ready();
    w.land("t1").unwrap();
    // a record without the field reads, and one without an override is written without it
    let r = w.dev();
    let c = git(&w.dir, &["rev-parse", "refs/spruce/branches/t1"]);
    let text = git(&w.dir, &["show", &format!("{c}:branch.toml")]);
    assert!(!text.contains("policy_override"), "{text}");
    assert_eq!(meta::read_commit(&r.git, &c).unwrap().policy_override, None);
}

// ---- the inputs change while it lands

/// Once, while this clone pushes: `remote_ref` of the remote becomes `to` (its objects are there already).
fn move_during_push(w: &World, remote_ref: &str, to: &str) {
    use std::os::unix::fs::PermissionsExt;
    let hook = w.dir.join(".git/hooks/pre-push");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let (mark, remote) = (w.root.join("raced"), w.remote.display());
    let script = format!(
        "#!/bin/sh\n[ -e '{mark}' ] && exit 0\ntouch '{mark}'\n\
         env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE git --git-dir='{remote}' update-ref {remote_ref} {to}\n",
        mark = mark.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn raced(w: &World) {
    assert!(w.root.join("raced").exists(), "the first attempt got as far as its push");
}

/// What `f` does to the remote's `r`, put off: the remote is as before, the commit `f` left there is returned.
fn put_off(w: &World, r: &str, f: impl FnOnce(&World)) -> String {
    let before = git(&w.remote, &["rev-parse", r]);
    f(w);
    let after = git(&w.remote, &["rev-parse", r]);
    assert_ne!(before, after);
    git(&w.remote, &["update-ref", r, &before]);
    // nor does this clone know of it
    if r.starts_with("refs/spruce/") {
        git(&w.dir, &["update-ref", r, &before]);
    }
    after
}

const T1: &str = "refs/spruce/branches/t1";

#[test]
fn a_change_request_that_comes_during_the_landing_stops_it() {
    let w = World::new(0);
    w.task("t1");
    w.ready();
    let main = w.main();
    let request = put_off(&w, T1, |w| w.review("Ann", "t1", Verdict::RequestChanges));
    move_during_push(&w, T1, &request);
    let found = blocked(w.land("t1"));
    raced(&w);
    assert_eq!(found.iter().map(|b| b.kind).collect::<Vec<_>>(), [NOT_READY, CHANGES], "{found:#?}");
    assert_eq!((w.main(), git(&w.remote, &["rev-parse", T1])), (main, request), "nothing landed, nothing was lost");
    assert_eq!(w.record("t1").status, Status::Open);
}

#[test]
fn an_override_records_what_it_bypassed_in_the_attempt_that_landed() {
    let w = World::new(0);
    w.task("t1");
    w.ready();
    let request = put_off(&w, T1, |w| w.review("Ann", "t1", Verdict::RequestChanges));
    move_during_push(&w, T1, &request);
    // at first there was nothing to override
    let o = w.land_over("t1", "hotfix").unwrap().policy_override.unwrap();
    raced(&w);
    assert_eq!(o.bypassed, ["not_ready", "changes_requested"]);
    assert_eq!(w.record("t1").policy_override, Some(o));
}

#[test]
fn a_head_or_a_threshold_that_changes_during_the_landing_is_asked_again() {
    // the branch goes on
    let w = World::new(0);
    w.task("t1");
    w.ready();
    let other = w.root.join("other");
    git(&w.root, &["clone", "-q", "-b", "t1", w.remote.to_str().unwrap(), "other"]);
    std::fs::write(other.join("more.txt"), "x\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "more"]);
    git(&other, &["push", "-q", "origin", "HEAD:refs/tmp/more"]);
    let (more, main) = (git(&other, &["rev-parse", "HEAD"]), w.main());
    git(&w.dir, &["switch", "-q", "--detach"]);
    move_during_push(&w, "refs/heads/t1", &more);
    let found = blocked(w.land("t1"));
    raced(&w);
    assert_eq!((found[0].kind, found[0].head.as_str(), found.len()), (NOT_READY, more.as_str(), 1));
    assert_eq!(w.main(), main);

    // main asks for more
    let w = World::new(0);
    w.task("t1");
    w.ready();
    let other = w.root.join("other");
    git(&w.root, &["clone", "-q", w.remote.to_str().unwrap(), "other"]);
    std::fs::write(other.join(".spruce/config.toml"), config("1")).unwrap();
    git(&other, &["commit", "-q", "-am", "two pairs of eyes"]);
    git(&other, &["push", "-q", "origin", "HEAD:refs/tmp/main"]);
    let strict = git(&other, &["rev-parse", "HEAD"]);
    move_during_push(&w, "refs/heads/main", &strict);
    let found = blocked(w.land("t1"));
    raced(&w);
    assert_eq!((found[0].kind, found[0].required_approvals, found.len()), (APPROVALS, 1, 1));
    assert_eq!(w.main(), strict);
}

// ---- overrides

#[test]
fn an_override_lands_and_stays_in_the_record() {
    let w = World::new(2);
    w.task("t1");
    w.review("Ann", "t1", Verdict::RequestChanges);
    // the preview says what would be bypassed and leaves no trace of it
    let before = w.refs();
    let r = w.dev().branch_merge("t1", &MergeOpts { dry_run: true, ..over("hotfix for the outage") }).unwrap();
    let want = policy::PolicyOverride {
        reason: "hotfix for the outage".into(),
        bypassed: vec!["not_ready".into(), "changes_requested".into(), "missing_approvals".into()],
    };
    assert_eq!((r.commit, r.policy_override.as_ref()), (None, Some(&want)));
    assert_eq!(w.refs(), before, "a preview writes nothing");
    assert_eq!(w.record("t1").policy_override, None);

    let r = w.land_over("t1", "  hotfix for the outage ").unwrap();
    assert_eq!(r.policy_override.as_ref(), Some(&want), "trimmed");
    assert!(!r.ready);
    // the branch is gone; the record is on the remote, for a clone that has never seen the branch
    assert!(!git(&w.remote, &["for-each-ref", "--format=%(refname)"]).contains("refs/heads/t1"));
    let c = w.root.join("fresh");
    setup::clone(w.remote.to_string_lossy().into(), c.clone(), opts("Bob")).unwrap();
    github::make_private(&c);
    let repo = Repo::open(&c, opts("Bob")).unwrap();
    assert_eq!(repo.branch("t1").unwrap().policy_override.as_ref(), Some(&want));
    let shown = branch::show(&repo, Some("t1".into())).unwrap();
    assert_eq!(shown.data["policy_override"]["reason"], "hotfix for the outage", "{}", shown.data);
    assert!(shown.human.contains("hotfix for the outage"), "{}", shown.human);
    assert_eq!(repo.verify().unwrap().violations, 0);
}

#[test]
fn an_override_that_was_not_needed_is_not_recorded() {
    let w = World::new(0);
    w.task("t1");
    w.ready();
    assert_eq!(w.land_over("t1", "just in case").unwrap().policy_override, None);
    assert_eq!(w.record("t1").policy_override, None);
}

#[test]
fn an_override_needs_a_reason_on_one_line() {
    let w = World::new(0);
    w.task("t1");
    let before = w.refs();
    for bad in ["", " ", "\t \n", "one\ntwo", "one\r\ntwo", "one\u{2028}two"] {
        for dry_run in [false, true] {
            let e = w.dev().branch_merge("t1", &MergeOpts { dry_run, ..over(bad) }).unwrap_err();
            let MergeError::Other(e) = e else { panic!("{bad:?}: {e:?}") };
            assert_eq!((e.slug.as_str(), e.code()), ("bad_override", 2), "{bad:?}");
        }
        let e = merge::merge_stack_with(&w.dev(), "t1".into(), Some(bad.into())).map(|o| o.data).unwrap_err();
        assert_eq!(e.slug, "bad_override", "{bad:?}");
    }
    // refused before anything else is looked at, also where there is nothing to override
    w.ready();
    let before_ready = w.refs();
    assert_eq!(slug(w.land_over("t1", "")), "bad_override");
    assert_eq!(w.refs(), before_ready);
    assert_ne!(before, before_ready);
}

#[test]
fn an_override_bypasses_nothing_else() {
    let over = || over("now");
    // no such branch; conflicts with main; files left conflicted; closed; merged; no description
    let w = World::new(0);
    assert_eq!(slug(w.dev().branch_merge("nope", &over())), "unknown_branch");
    w.task("t1");
    w.detach();
    w.task("t2");
    std::fs::write(w.dir.join("t1.txt"), "other\n").unwrap();
    work::commit(&w.dev(), vec![], true, false).unwrap();
    let before = w.refs();
    w.dev().branch_merge("t1", &over()).unwrap();
    assert_ne!(w.refs(), before);
    let before = w.refs();
    assert_eq!(slug(w.dev().branch_merge("t2", &over())), "conflict");
    assert_eq!(slug(w.dev().branch_merge("t1", &over())), "already_merged");
    assert_eq!(w.refs(), before);
    // the main and the tree it must land on
    w.detach();
    w.task("t3");
    let before = w.refs();
    let o = MergeOpts { expect_main: Some("0".repeat(40)), ..over() };
    assert_eq!(slug(w.dev().branch_merge("t3", &o)), "main_moved");
    let o = MergeOpts { expect_tree: Some("0".repeat(40)), ..over() };
    assert_eq!(slug(w.dev().branch_merge("t3", &o)), "main_moved");
    // uncommitted work
    std::fs::write(w.dir.join("t3.txt"), "2\n").unwrap();
    assert_eq!(slug(w.dev().branch_merge("t3", &over())), "dirty");
    git(&w.dir, &["checkout", "-q", "t3.txt"]);
    assert_eq!(w.refs(), before);
    // a file another task holds a lock on
    w.detach();
    w.task("t4");
    locks::lock_cmd(&w.dev(), vec!["t3.txt".into()], None).unwrap();
    let before = w.refs();
    assert_eq!(slug(w.dev().branch_merge("t3", &over())), "locked");
    assert_eq!(w.refs(), before);
    locks::unlock_cmd(&w.dev(), vec!["t3.txt".into()], false).unwrap();
    // a branch with files left conflicted
    meta::mutate(&w.dev(), "t3", "conflicts", |m| {
        m.conflicts = vec![meta::Conflict { path: "t3.txt".into(), ..Default::default() }];
        Ok(())
    })
    .unwrap();
    assert_eq!(slug(w.dev().branch_merge("t3", &over())), "unresolved_conflicts");
    // a closed one
    branch::close(&w.dev(), vec!["t3".into()], None).unwrap();
    assert_eq!(slug(w.dev().branch_merge("t3", &over())), "closed");
}

#[test]
fn an_override_does_not_bypass_safe_mode() {
    // built here, so that no file of the repository holds one
    let token = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    let w = World::new(0);
    w.task("t1");
    w.push("key.txt", &format!("{token}\n"));
    let w = w.safe(true);
    let before = w.refs();
    let e = w.land_over("t1", "now").unwrap_err();
    assert_eq!(e.slug(), safe::BLOCKED, "{e:?}");
    // nor may the reason carry one, and the refusal does not repeat it
    let e = w.land_over("t1", &format!("because {token}")).unwrap_err();
    assert_eq!(e.slug(), safe::BLOCKED, "{e:?}");
    assert!(!format!("{e:?}").contains(&token), "{e:?}");
    assert_eq!(w.refs(), before);
}

// ---- stacks

/// p <- c <- g, every one pushed, none ready.
fn stack(w: &World) {
    w.task("p");
    w.task_on("c", Some("p"));
    w.task_on("g", Some("c"));
}

fn all_ready(w: &World) {
    for b in ["p", "c", "g"] {
        w.switch(b);
        w.ready();
    }
}

fn land_stack(w: &World, reason: Option<&str>) -> Result<serde_json::Value, MergeError> {
    let out = merge::merge_stack_with(&w.dev(), "g".into(), reason.map(String::from));
    out.map(|o| o.data).map_err(MergeError::from)
}

#[test]
fn a_blocked_upper_branch_stops_the_whole_stack_before_it_starts() {
    for safe in [false, true] {
        let w = World::new(1).safe(safe);
        stack(&w);
        all_ready(&w);
        for b in ["p", "c", "g"] {
            w.review("Ann", b, Verdict::Approve);
        }
        w.review("Bob", "g", Verdict::RequestChanges);
        w.ready();
        let found = w.refused(&[CHANGES], || land_stack(&w, None));
        assert_eq!(found[0].branch, "g", "safe {safe}");
        assert_eq!(w.record("p").status, Status::Open);
        // what is in the way of every branch is said at once
        w.review("Bob", "p", Verdict::RequestChanges);
        let found = w.refused(&[NOT_READY, CHANGES, CHANGES], || land_stack(&w, None));
        let of: Vec<&str> = found.iter().map(|b| b.branch.as_str()).collect();
        assert_eq!(of, ["p", "p", "g"], "safe {safe}");
    }
}

#[test]
fn a_stack_lands_from_the_bottom() {
    for safe in [false, true] {
        let w = World::new(1).safe(safe);
        stack(&w);
        all_ready(&w);
        for b in ["p", "c", "g"] {
            w.review("Ann", b, Verdict::Approve);
        }
        let main = w.main();
        let v = land_stack(&w, None).unwrap();
        assert_eq!(v["merged"], serde_json::json!(["p", "c", "g"]), "safe {safe}: {v:#}");
        assert!(v["landings"].as_array().unwrap().iter().all(|l| l["policy_override"].is_null()), "{v:#}");
        let subjects = git(&w.remote, &["log", "--reverse", "--format=%s", &format!("{main}..main")]);
        assert_eq!(subjects, "Task p\nTask c\nTask g");
        assert_eq!(w.dev().verify().unwrap().violations, 0);
    }
}

#[test]
fn an_override_of_a_stack_is_recorded_where_it_was_needed() {
    for safe in [false, true] {
        let w = World::new(0).safe(safe);
        stack(&w);
        all_ready(&w);
        w.review("Ann", "c", Verdict::RequestChanges);
        w.switch("g");
        w.push("g.txt", "2\n");
        let v = land_stack(&w, Some("release day")).unwrap();
        let of = |b: &str| w.record(b).policy_override.map(|o| (o.reason, o.bypassed.join(" ")));
        assert_eq!(of("p"), None, "safe {safe}");
        assert_eq!(of("c"), Some(("release day".into(), "not_ready changes_requested".into())));
        assert_eq!(of("g"), Some(("release day".into(), "not_ready".into())));
        assert!(v["landings"][0]["policy_override"].is_null(), "{v:#}");
        assert_eq!(v["landings"][2]["policy_override"]["bypassed"], serde_json::json!(["not_ready"]));
    }
}

// ---- undo

#[test]
fn undo_does_not_go_round_the_required_approvals() {
    let w = World::new(1);
    w.task("t1");
    w.ready();
    w.review("Ann", "t1", Verdict::Approve);
    let landed = w.land("t1").unwrap().commit.unwrap();
    let e = oplog::undo(&w.dev(), None, false).map(|o| o.data).unwrap_err();
    assert_eq!((e.slug.as_str(), e.code()), (policy::SLUG, 9), "{}", e.message);
    assert_eq!(w.main(), landed);
    // where nobody has to approve, it is as it was
    let w = World::new(0);
    w.task("t1");
    let main = w.main();
    w.land_over("t1", "oops").unwrap();
    oplog::undo(&w.dev(), None, false).unwrap();
    assert_eq!(
        git(&w.remote, &["rev-parse", "main^{tree}"]),
        git(&w.remote, &["rev-parse", &format!("{main}^{{tree}}")])
    );
    let m = w.record("t1");
    assert_eq!((m.status, m.policy_override), (Status::Open, None), "it has not landed");
}

// ---- a program that lands by itself

/// The way CM works: main is a local branch, a bare remote holds the branches and their records. Every branch of
/// `names` has one commit and is adopted.
fn train_world(tmp: &Path, names: &[&str]) -> (PathBuf, PathBuf, Repo) {
    let (remote, work) = (tmp.join("remote.git"), tmp.join("work"));
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "start"]);
    git(&work, &["remote", "add", "origin", &remote.to_string_lossy()]);
    github::make_private(&work);
    git(&work, &["push", "-q", "origin", "main"]);
    let repo = Repo::open(&work, Options { main: Some(Main::Local("main".into())), ..opts("CM") }).unwrap();
    for name in names {
        git(&work, &["switch", "-q", "-c", name, "main"]);
        std::fs::write(work.join(format!("{name}.txt")), "1\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", &format!("{name} work")]);
        git(&work, &["switch", "-q", "--detach", "main"]);
        let a = Adopt {
            name: name.to_string(),
            description: format!("Do {name}"),
            external_id: Some(format!("{name}#01")),
            push: true,
            ..Adopt::default()
        };
        repo.branch_adopt(a).unwrap();
    }
    (work, remote, repo)
}

/// A Batch as CM's train makes one (`examples/cm_row`): `git merge --no-ff` of each branch with the record's trailers
/// in a worktree of its own, then main moves to it (`Repo::update_local`). Returns the landings, oldest first.
fn batch(work: &Path, repo: &Repo, names: &[&str]) -> Vec<String> {
    let main = git(work, &["rev-parse", "main"]);
    let dir = work.with_file_name(format!("batch-{}", names.join("-")));
    git(work, &["worktree", "add", "-q", "--detach", dir.to_str().unwrap(), "main"]);
    let landings: Vec<String> = names
        .iter()
        .map(|b| {
            let msg = format!("Merge {b}\n\n{}Committed-By: CM", meta::trailers(&repo.branch(b).unwrap()));
            git(&dir, &["merge", "-q", "--no-ff", "--no-edit", "-m", &msg, b]);
            git(&dir, &["rev-parse", "HEAD"])
        })
        .collect();
    let top = landings.last().unwrap().clone();
    repo.update_local(&[RefUpdate { src: Some(top), dst: "refs/heads/main".into(), expect: Some(main) }]).unwrap();
    landings
}

#[test]
fn a_train_that_moves_main_itself_registers_what_it_landed() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, remote, repo) = train_world(tmp.path(), &["one", "two", "late"]);
    for b in ["one", "two"] {
        assert_eq!(repo.merge_blockers(b, None).unwrap()[0].kind, NOT_READY, "adopting is not marking ready");
        let head = git(&work, &["rev-parse", b]);
        repo.branch_ready(b, Some(&head), None).unwrap();
        assert_eq!(repo.merge_blockers(b, Some(&head)).unwrap(), [], "this is what CM asks before it moves main");
    }
    let landings = batch(&work, &repo, &["one", "two"]);
    for (b, sha) in ["one", "two"].iter().zip(&landings) {
        let m = repo.branch_merged(b, sha, Some("CM <cm@example.com>".into())).unwrap();
        assert_eq!((m.status, m.merged_as.as_ref(), m.policy_override), (Status::Merged, Some(sha), None));
        assert!(!git(&remote, &["for-each-ref", &format!("refs/spruce/branches/{b}")]).is_empty());
    }
    let v = repo.verify().unwrap();
    assert_eq!((v.violations, v.checked.len()), (0, 2), "{v:#?}");

    // `late` is not ready and has a change request: `merge_blockers` says so, and it is the only one that does. Main has
    // moved by the time `branch_merged` is called: it registers that, it does not refuse it.
    review::add(&repo, "late", Verdict::RequestChanges, "not like this").unwrap();
    let found = repo.merge_blockers("late", None).unwrap();
    assert_eq!(found.iter().map(|b| b.kind).collect::<Vec<_>>(), [NOT_READY, CHANGES]);
    let landings = batch(&work, &repo, &["late"]);
    let m = repo.branch_merged("late", &landings[0], None).unwrap();
    assert_eq!((m.status, m.policy_override), (Status::Merged, None));
    let v = repo.verify().unwrap();
    assert_eq!((v.violations, v.checked.len()), (0, 3), "{v:#?}");
}
