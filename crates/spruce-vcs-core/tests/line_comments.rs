//! Threads on lines of a branch's diff through the library: making them, following their lines through what happens to
//! the branch, and the requested fixes that keep it from landing.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::meta::{self, Status};
use spruce_vcs_core::ops::{branch, setup, work};
use spruce_vcs_core::review::{self, Review, Verdict};
use spruce_vcs_core::{
    BlockerKind, Error, Identity, MergeError, MergeOpts, NewThread, Options, Point, Repo, ReviewThread, Side,
};
use std::path::{Path, PathBuf};

fn isolated() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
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

struct World {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
}

/// `line 1` … `line n`, each its own.
fn numbered(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

impl World {
    /// main has `a.txt` (ten lines) and `gone.txt`; the task `t1` changes line 5 of `a.txt`, deletes line 8 of it and adds
    /// `new.txt`.
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), numbered(10)).unwrap();
        std::fs::write(dir.join("gone.txt"), "going\n").unwrap();
        std::fs::write(dir.join("logo.bin"), b"\0\x01\x02").unwrap();
        setup::init(dir.clone(), None, Some(root.join("remote.git")), DEFAULT_CONFIG, opts("Dev")).unwrap();
        github::make_private(&dir);
        let w = World { _tmp: tmp, dir };
        branch::start(&w.dev(), vec!["Task".into()], Some("t1".into()), false, None).unwrap();
        w.write("a.txt", &numbered(10).replace("line 5\n", "line five\n").replace("line 8\n", ""));
        w.write("new.txt", "one\ntwo\nthree\n");
        w.push();
        w
    }

    fn by(&self, who: &str) -> Repo {
        Repo::open(&self.dir, opts(who)).unwrap()
    }

    fn dev(&self) -> Repo {
        self.by("Dev")
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap()
    }

    /// Checkpoint everything and push it; the new head.
    fn push(&self) -> String {
        work::commit(&self.dev(), vec![], true, false).unwrap();
        self.dev().head().unwrap()
    }

    fn put(&self, file: &str, text: &str) -> String {
        self.write(file, text);
        self.push()
    }

    fn try_on(&self, path: &str, side: Side, (from, to): (u64, u64)) -> Result<ReviewThread, Error> {
        let p = |line| Point { path: path.into(), side, line };
        self.by("Ann").review_comment("t1", &new(p(from), Some(p(to)), false))
    }

    /// A thread of Ann on lines of the new side.
    fn on(&self, path: &str, from: u64, to: u64) -> ReviewThread {
        self.try_on(path, Side::New, (from, to)).unwrap()
    }

    fn fix(&self, path: &str, line: u64) -> ReviewThread {
        let at = Point { path: path.into(), side: Side::New, line };
        self.by("Ann").review_comment("t1", &new(at, None, true)).unwrap()
    }

    fn thread(&self, id: &str) -> ReviewThread {
        self.dev().review_thread("t1", id).unwrap()
    }

    /// `path:first-last` of a thread now, `outdated`.
    fn now(&self, id: &str) -> String {
        let t = self.thread(id);
        assert_eq!(t.outdated, t.current.is_none());
        if t.outdated { "outdated".into() } else { t.place() }
    }

    fn verdict(&self, who: &str, verdict: Verdict) {
        review::add(&self.by(who), "t1", verdict, "words").unwrap();
    }

    fn ready(&self) {
        branch::ready(&self.dev(), false).unwrap();
    }

    fn is_ready(&self) -> bool {
        meta::is_ready(&self.dev(), &self.dev().branch("t1").unwrap())
    }

    /// The threads the merge policy names, and whether a general request is among what it says; `None`: it lets it land.
    fn blocked(&self) -> Option<(Vec<String>, bool)> {
        let r = self.dev();
        let found = r.merge_blockers("t1", None).unwrap();
        let b = found.iter().find(|b| b.kind == BlockerKind::ChangesRequested);
        // everybody says the same
        let m = r.branch("t1").unwrap();
        assert_eq!(review::changes_requested(&r, &m), b.is_some());
        let shown = spruce_vcs_core::ops::review::review(&r, Some("t1".into()), None, false, false).unwrap();
        assert_eq!(shown.data["changes_requested"], b.is_some());
        assert_eq!(shown.data["open"].as_array().unwrap().is_empty(), b.is_none());
        let st = work::status(&r).unwrap();
        assert_eq!(st.data["changes_requested"], shown.data["open"]);
        b.map(|b| (b.threads.clone(), b.message.contains("requested changes on t1")))
    }
}

fn new(from: Point, to: Option<Point>, request_fix: bool) -> NewThread {
    NewThread { from, to, text: "Why?".into(), request_fix, at: None }
}

#[test]
fn threads_on_added_deleted_and_unchanged_lines_keep_what_they_were_made_on() {
    let w = World::new();
    let r = w.dev();
    let (base, head) = (r.main_head().unwrap(), r.head().unwrap());
    let t = w.on("a.txt", 5, 6);
    assert!(t.id.starts_with("t-") && t.id.len() == 14, "{}", t.id);
    assert_eq!((t.state, t.author.as_str(), t.text.as_str()), ("open", "Ann", "Why?"));
    assert!(!t.request_fix && !t.blocking && !t.outdated && t.github.is_none());
    let o = &t.original;
    assert_eq!((&o.commit, &o.base, o.path.as_str(), o.side), (&head, &base, "a.txt", Side::New));
    assert_eq!((o.start_line, o.end_line, o.snippet.as_str()), (5, 6, "line five\nline 6"));
    assert_eq!(
        (o.before.join(","), o.after.join(",")),
        ("line 2,line 3,line 4".into(), "line 7,line 9,line 10".into())
    );
    // a deleted line is on the old side; an unchanged one on both
    let old = w.try_on("a.txt", Side::Old, (8, 8)).unwrap();
    assert_eq!((old.original.snippet.as_str(), old.place().as_str()), ("line 8", "a.txt:8 (old)"));
    assert_eq!(old.current.unwrap().commit, base);
    assert_eq!(w.try_on("a.txt", Side::Old, (9, 9)).unwrap().original.snippet, "line 9");
    assert_eq!(w.on("a.txt", 8, 8).original.snippet, "line 9");
    assert_eq!(w.on("new.txt", 1, 3).original.before, Vec::<String>::new());

    // nothing of it is a comment of the general review
    let kept = review::read(&r.git, "t1");
    assert_eq!((kept.comments.len(), kept.threads.len()), (0, 5));
}

#[test]
fn selections_that_are_none_are_refused_and_leave_nothing() {
    let w = World::new();
    let at = |path: &str, side, line| Point { path: path.into(), side, line };
    let slug = |t: NewThread| w.by("Ann").review_comment("t1", &t).unwrap_err().slug.clone();
    let one = at("a.txt", Side::New, 1);
    assert_eq!(slug(new(one.clone(), Some(at("new.txt", Side::New, 2)), false)), "cross_file_range");
    assert_eq!(slug(new(one.clone(), Some(at("a.txt", Side::Old, 2)), false)), "cross_side_range");
    for (from, to) in [(0, 1), (3, 2), (9, 10), (1, u64::MAX)] {
        assert_eq!(w.try_on("a.txt", Side::New, (from, to)).unwrap_err().slug, "invalid_range", "{from}-{to}");
    }
    assert_eq!(w.try_on("new.txt", Side::Old, (1, 1)).unwrap_err().slug, "unknown_path");
    assert_eq!(w.try_on("nope.txt", Side::New, (1, 1)).unwrap_err().slug, "unknown_path");
    assert_eq!(w.try_on("logo.bin", Side::New, (1, 1)).unwrap_err().slug, "binary_file");
    assert_eq!(slug(NewThread { text: " \n".into(), ..new(one.clone(), None, false) }), "empty_comment");
    let elsewhere = NewThread { at: Some("0".repeat(40)), ..new(one, None, false) };
    assert_eq!(slug(elsewhere), "unknown_revision");
    assert!(review::read(&w.dev().git, "t1").threads.is_empty());
    let e = w.by("Ann").review_reply("t1", "t-0", "x").unwrap_err();
    assert_eq!(e.slug, "unknown_thread");
}

#[test]
fn lines_are_followed_through_insertions_renames_and_edits_nearby() {
    let w = World::new();
    let (mid, last, old) = (w.on("a.txt", 5, 6), w.on("a.txt", 9, 9), w.try_on("a.txt", Side::Old, (8, 8)).unwrap());
    let head = w.put("a.txt", &format!("first\nsecond\n{}", w.read("a.txt")));
    assert_eq!((w.now(&mid.id), w.now(&last.id)), ("a.txt:7-8".into(), "a.txt:11".into()));
    // a line next to them changes, others go
    w.put("a.txt", &w.read("a.txt").replace("line 7\n", "line seven\n").replace("first\n", "").replace("line 2\n", ""));
    assert_eq!((w.now(&mid.id), w.now(&last.id)), ("a.txt:5-6".into(), "a.txt:9".into()));
    // renamed, and changed in the same step
    std::fs::rename(w.dir.join("a.txt"), w.dir.join("b.txt")).unwrap();
    w.put("b.txt", &format!("zero\n{}", w.read("b.txt")));
    assert_eq!((w.now(&mid.id), w.now(&last.id)), ("b.txt:6-7".into(), "b.txt:10".into()));
    // the old side is main's: the branch does not move it
    assert_eq!(w.now(&old.id), "a.txt:8 (old)");
    // what was reviewed is as it was
    assert_eq!(w.thread(&mid.id).original, mid.original);
    // and a thread may be made on a commit the branch has left behind
    let p = Point { path: "a.txt".into(), side: Side::New, line: 1 };
    let t = w.by("Ann").review_comment("t1", &NewThread { at: Some(head), ..new(p, None, false) }).unwrap();
    assert_eq!((t.original.snippet.as_str(), t.outdated), ("first", true));
}

#[test]
fn a_file_renamed_twice_and_rewritten_is_followed_commit_by_commit() {
    let w = World::new();
    let t = w.on("new.txt", 2, 2);
    std::fs::rename(w.dir.join("new.txt"), w.dir.join("mid.txt")).unwrap();
    w.push();
    std::fs::rename(w.dir.join("mid.txt"), w.dir.join("end.txt")).unwrap();
    w.push();
    // git sees no rename from the first commit to this one
    w.put("end.txt", &format!("one\ntwo\nthree\n{}", (0..40).map(|i| format!("filler {i}\n")).collect::<String>()));
    assert_eq!(w.now(&t.id), "end.txt:2");
}

#[test]
fn lines_that_are_gone_or_could_be_two_are_outdated() {
    let w = World::new();
    let (edited, inside, gone) = (w.on("a.txt", 5, 5), w.on("a.txt", 1, 3), w.on("new.txt", 2, 2));
    w.write("a.txt", &w.read("a.txt").replace("line five\n", "line 5!\n").replace("line 2\n", "line 2\nbetween\n"));
    std::fs::remove_file(w.dir.join("new.txt")).unwrap();
    w.push();
    for t in [&edited, &inside, &gone] {
        assert_eq!(w.now(&t.id), "outdated");
        assert_eq!(w.thread(&t.id).original, t.original, "with everything it was made on");
    }
    // back again: found again
    w.put("new.txt", "one\ntwo\nthree\n");
    assert_eq!(w.now(&gone.id), "new.txt:2");

    // a second equal line right beside it: which one is it?
    let dup = w.on("new.txt", 2, 2);
    w.put("new.txt", "one\ntwo\ntwo\nthree\n");
    assert_eq!(w.now(&dup.id), "outdated");
    // the same line elsewhere, with nothing of the context, is no question
    w.put("new.txt", "one\ntwo\nthree\nfour\ntwo\n");
    assert_eq!(w.now(&dup.id), "new.txt:2");
}

#[test]
fn a_block_that_moves_is_found_by_its_text_and_a_copy_of_it_is_not() {
    let w = World::new();
    let block = "fn total(list: &[u64]) -> u64 {\n    list.iter().sum()\n}\n";
    let rest = numbered(30);
    w.put("m.rs", &format!("{block}{rest}"));
    let t = w.on("m.rs", 1, 3);
    w.put("m.rs", &format!("{rest}{block}"));
    assert_eq!(w.now(&t.id), "m.rs:31-33");
    w.put("m.rs", &format!("{rest}{block}between\n{block}"));
    assert_eq!(w.now(&t.id), "outdated");
    // the lines after it tell the two apart
    w.put("m.rs", &format!("{rest}{block}{rest}{block}"));
    assert_eq!(w.now(&t.id), "m.rs:31-33");
}

#[test]
fn a_requested_fix_blocks_until_it_is_resolved_and_by_nothing_else() {
    let w = World::new();
    w.ready();
    w.on("a.txt", 1, 1);
    assert!(w.is_ready(), "a thread alone changes nothing");
    assert_eq!(w.blocked(), None);
    let (one, two) = (w.fix("a.txt", 5), w.fix("new.txt", 1));
    assert!(one.blocking && one.request_fix);
    assert!(!w.is_ready(), "no longer ready");
    let both = Some((vec![one.id.clone(), two.id.clone()], false));
    assert_eq!(w.blocked(), both);
    w.ready();
    assert_eq!(w.blocked(), both, "ready");
    w.verdict("Bob", Verdict::Approve);
    w.verdict("Ann", Verdict::Approve);
    assert_eq!(w.blocked(), both, "approvals");
    w.dev().review_reply("t1", &one.id, "done").unwrap();
    assert_eq!(w.blocked(), both, "a reply");
    std::fs::remove_file(w.dir.join("new.txt")).unwrap();
    w.push();
    w.ready();
    assert_eq!(w.now(&two.id), "outdated");
    assert_eq!(w.blocked(), both, "a push that takes the lines away");
    let MergeError::Policy { blockers } = w.dev().branch_merge("t1", &MergeOpts::default()).unwrap_err() else {
        panic!("another refusal")
    };
    assert_eq!(blockers.len(), 1);
    assert_eq!(blockers[0].threads, [one.id.clone(), two.id.clone()]);
    assert!(blockers[0].next.iter().any(|n| n.contains(&format!("--resolve {}", one.id))), "{:?}", blockers[0].next);

    // a general request beside them keeps its own rules
    w.verdict("Bob", Verdict::RequestChanges);
    assert_eq!(w.blocked(), Some((vec![one.id.clone(), two.id.clone()], true)));
    let t = w.dev().review_resolve("t1", &one.id, Some("renamed")).unwrap();
    assert_eq!((t.state, t.blocking, t.replies.len()), ("resolved", false, 2));
    assert_eq!(t.resolved.unwrap().author, "Dev");
    assert_eq!(w.blocked(), Some((vec![two.id.clone()], true)), "one after the other");
    w.dev().review_resolve("t1", &two.id, None).unwrap();
    assert_eq!(w.blocked(), Some((vec![], true)), "the general one stands");
    w.verdict("Bob", Verdict::Approve);
    assert_eq!(w.blocked(), None, "an approval ends that");
    // a push ends a general request, and not a fix that is open again
    w.verdict("Bob", Verdict::RequestChanges);
    w.ready();
    w.dev().review_reopen("t1", &one.id, None).unwrap();
    assert!(!w.is_ready());
    w.put("a.txt", "all new\n");
    assert_eq!(w.blocked(), Some((vec![one.id.clone()], false)));
    w.dev().review_resolve("t1", &one.id, None).unwrap();
    w.ready();
    w.dev().branch_merge("t1", &MergeOpts::default()).unwrap();
    // the history stays with the landed task
    assert_eq!(w.dev().branch("t1").unwrap().status, Status::Merged);
    let all = w.dev().review_threads("t1").unwrap();
    assert_eq!(all.iter().map(|t| t.state).collect::<Vec<_>>(), ["open", "resolved", "resolved"]);
    assert_eq!(all[1].replies.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["done", "renamed"]);
    let at = Point { path: "a.txt".into(), side: Side::New, line: 1 };
    assert_eq!(w.by("Ann").review_comment("t1", &new(at, None, true)).unwrap_err().slug, "not_open");
}

#[test]
fn resolving_twice_writes_once() {
    let w = World::new();
    let t = w.fix("a.txt", 5);
    w.dev().review_resolve("t1", &t.id, None).unwrap();
    let record = || w.dev().git.rev(&meta::meta_ref("t1"));
    let before = record();
    let again = w.by("Ann").review_resolve("t1", &t.id, None).unwrap();
    assert_eq!(again.resolved.unwrap().author, "Dev");
    assert_eq!(record(), before);
}

#[test]
fn replies_at_the_same_time_are_all_kept() {
    let w = World::new();
    let t = w.on("a.txt", 5, 5);
    let clone = |n: usize| {
        let dir = w.dir.parent().unwrap().join(format!("c{n}"));
        let from = w.dir.parent().unwrap().join("remote.git");
        setup::clone(from.to_str().unwrap().into(), dir.clone(), opts("Dev")).unwrap();
        github::make_private(&dir);
        dir
    };
    let dirs: Vec<PathBuf> = (0..2).map(clone).chain([w.dir.clone(), w.dir.clone()]).collect();
    std::thread::scope(|s| {
        for (n, dir) in dirs.iter().enumerate() {
            let id = &t.id;
            s.spawn(move || {
                let r = Repo::open(dir, opts(&format!("R{n}"))).unwrap();
                r.review_reply("t1", id, "same words").unwrap();
                review::add(&r, "t1", Verdict::Comment, "a general one").unwrap();
            });
        }
    });
    w.dev().fetch().unwrap();
    let t = w.thread(&t.id);
    let mut who: Vec<&str> = t.replies.iter().map(|r| r.author.as_str()).collect();
    who.sort();
    assert_eq!(who, ["R0", "R1", "R2", "R3"]);
    let ids: std::collections::HashSet<&str> = t.replies.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids.len(), 4, "equal words are different messages");
    assert_eq!(review::read(&w.dev().git, "t1").comments.len(), 4);
}

#[test]
fn records_of_before_are_read_and_general_reviews_stay_as_they_were() {
    let old = "[[comment]]\ntime = \"2026-01-01T00:00:00Z\"\nauthor = \"Ann\"\nverdict = \"request_changes\"\nhead = \"abc\"\ntext = \"x\"\n";
    let r: Review = toml::from_str(old).unwrap();
    assert_eq!((r.comments.len(), r.threads.len()), (1, 0));
    assert!(r.requests("abc").general.is_some() && r.requests("def").is_empty());
    assert_eq!(toml::to_string(&r).unwrap(), old, "written as before while there are no threads");
    // a thread with only what a thread cannot be without
    let few = format!(
        "{old}\n[[thread]]\nid = \"t-1\"\nauthor = \"Ann\"\ntime = \"t\"\n[thread.anchor]\ncommit = \"abc\"\npath = \"a\"\nstart_line = 1\nend_line = 1\n"
    );
    let r: Review = toml::from_str(&few).unwrap();
    assert!(r.thread("t-1").is_some_and(|t| !t.is_open_fix() && t.anchor.side == Side::New));
}

#[test]
fn safe_mode_asks_about_threads_under_the_name_of_the_record() {
    let w = World::new();
    let t = w.on("a.txt", 5, 5);
    let config: &Path = &w.dir.join(".git/spruce/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, "safe = true\n[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n")
        .unwrap();
    let names = |e: Error| {
        assert_eq!(e.slug, "safe_blocked", "{}", e.message);
        let list = e.data["safe"]["findings"].as_array().unwrap().clone();
        list.iter().map(|x| x["record"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let at = Point { path: "a.txt".into(), side: Side::New, line: 1 };
    let secret = NewThread { text: "zebra-7".into(), ..new(at, None, false) };
    assert_eq!(names(w.dev().review_comment("t1", &secret).unwrap_err()), ["review.toml#thread[1].text"]);
    assert_eq!(
        names(w.dev().review_reply("t1", &t.id, "zebra-7").unwrap_err()),
        ["review.toml#thread[0].reply[0].text"]
    );
    w.dev().review_reply("t1", &t.id, "fine").unwrap();
    assert_eq!(w.thread(&t.id).replies.len(), 1);
}
