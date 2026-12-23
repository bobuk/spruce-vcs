//! Path owners (`.spruce/owners`) through the library: the rules, whose approval counts for which change, every way to
//! land, stacks, and what `verify` finds in what has landed.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::ops::{branch, merge, setup, work};
use spruce_vcs_core::owners::{CODEOWNERS, PATH, Rules};
use spruce_vcs_core::policy::{self, BlockerKind};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::review::{self, Comment, Review, Verdict};
use spruce_vcs_core::{
    Blocker, Identity, Main, MergeError, MergeOpts, Merged, Options, OwnedPath, PathOwners, Repo, landing, oplog,
};
use std::path::{Path, PathBuf};
use std::process::Command;

const OWNERS: BlockerKind = BlockerKind::MissingOwnerApprovals;
const RULES: BlockerKind = BlockerKind::InvalidOwnerRules;
const NOT_READY: BlockerKind = BlockerKind::NotReady;
const APPROVALS: BlockerKind = BlockerKind::MissingApprovals;

const OK: Verdict = Verdict::Approve;
const NO: Verdict = Verdict::RequestChanges;
const WORDS: Verdict = Verdict::Comment;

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

/// `Ann`: Ann <ann@example.com>; `Ann <a@b>`: just that.
fn opts(who: &str) -> Options {
    let (name, email) = match who.split_once(" <") {
        Some((n, e)) => (n.to_string(), e.trim_end_matches('>').to_string()),
        None => (who.to_string(), format!("{}@example.com", who.to_lowercase())),
    };
    Options { identity: Some(Identity { name, email, signing_key: None }), git_env: isolated(), ..Options::default() }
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

fn write(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    dir: PathBuf,
    remote: PathBuf,
    safe: bool,
}

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";

impl World {
    /// A project with a remote. Its main has `pay/a.txt`, `pay/b.txt` (ten lines each), `free.txt` and these rules.
    fn new(rules: &str) -> World {
        World::with(0, rules)
    }

    fn with(required: u64, rules: &str) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (dir, remote) = (root.join("work"), root.join("remote.git"));
        for f in ["pay/a.txt", "pay/b.txt", "free.txt"] {
            write(&dir, f, TEN);
        }
        if !rules.is_empty() {
            write(&dir, PATH, rules);
        }
        let config = DEFAULT_CONFIG.replace("required_approvals = 0 ", &format!("required_approvals = {required} "));
        setup::init(dir.clone(), None, Some(remote.clone()), &config, opts("Dev")).unwrap();
        github::make_private(&dir);
        World { _tmp: tmp, root, dir, remote, safe: false }
    }

    fn safe(mut self, on: bool) -> World {
        self.safe = on;
        self
    }

    fn by(&self, who: &str) -> Repo {
        Repo::open(&self.dir, if self.safe { opts(who).safe() } else { opts(who) }).unwrap()
    }

    fn dev(&self) -> Repo {
        self.by("Dev")
    }

    fn start(&self, name: &str, on: Option<&str>) {
        let r = self.dev();
        let words = format!("Task {name}");
        match on {
            None => branch::start(&r, vec![words], Some(name.into()), false, None).unwrap(),
            Some(p) => branch::start_on(&r, &words, Some(name.into()), false, None, Some(p.into())).unwrap(),
        };
    }

    /// Whatever `f` does to the files, committed on the current branch, pushed and marked ready; the new head.
    fn edit(&self, f: impl FnOnce(&Path)) -> String {
        f(&self.dir);
        let r = self.dev();
        work::commit(&r, vec![], true, false).unwrap();
        branch::ready(&self.dev(), false).unwrap();
        r.head().unwrap()
    }

    fn put(&self, file: &str, text: &str) -> String {
        self.edit(|d| write(d, file, text))
    }

    /// A ready task with this one change.
    fn task(&self, name: &str, file: &str, text: &str) -> String {
        self.start(name, None);
        self.put(file, text)
    }

    fn review(&self, who: &str, name: &str, verdict: Verdict) {
        review::add(&self.by(who), name, verdict, "words").unwrap();
    }

    /// What a sync of the pull request adds to the record.
    fn synced(&self, name: &str, login: &str, verdict: Verdict, head: &str, time: &str) {
        let r = self.dev();
        let (m, old) = meta::read(&r.git, name).unwrap().unwrap();
        let mut review: Review = review::read_at(&r.git, &old);
        review.comments.push(Comment {
            time: time.into(),
            author: format!("github:@{login}"),
            verdict,
            head: head.into(),
            text: String::new(),
        });
        let blob = r.write_blob(toml(&review).as_bytes()).unwrap();
        let parents = [old.clone(), m.head.clone()];
        let new = meta::write_with(&r.git, &m, &parents, "pr sync", &[(review::FILE.into(), blob)]).unwrap();
        r.push(&[RefUpdate { src: Some(new), dst: meta::meta_ref(name), expect: Some(old) }]).unwrap();
    }

    fn detach(&self) {
        branch::switch(&self.dev(), None, true).unwrap();
    }

    fn switch(&self, name: &str) {
        branch::switch(&self.dev(), Some(name.into()), false).unwrap();
    }

    fn land(&self, name: &str) -> Result<Merged, MergeError> {
        self.dev().branch_merge(name, &MergeOpts::default())
    }

    fn landed(&self, name: &str) -> String {
        self.land(name).unwrap_or_else(|e| panic!("{name}: {e}")).commit.unwrap()
    }

    /// Every ref of the clone and of the remote but the tracking ones.
    fn refs(&self) -> Vec<String> {
        let of = |d: &Path| git(d, &["for-each-ref", "--format=%(refname) %(objectname)"]);
        let all = of(&self.dir) + "\n--\n" + &of(&self.remote);
        all.lines().filter(|l| !l.starts_with("refs/remotes/")).map(String::from).collect()
    }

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

    /// The landing of `name` is refused for its owners alone; what they say.
    fn unowned(&self, name: &str) -> PathOwners {
        self.refused(&[OWNERS], || self.land(name)).remove(0).path_owners.unwrap()
    }

    /// Someone moves main with plain git.
    fn outside(&self, f: impl FnOnce(&Path)) -> String {
        let c = self.root.join("outside");
        if !c.exists() {
            git(&self.root, &["clone", "-q", self.remote.to_str().unwrap(), "outside"]);
        }
        git(&c, &["fetch", "-q"]);
        git(&c, &["switch", "-q", "--detach", "origin/main"]);
        f(&c);
        git(&c, &["add", "-A"]);
        git(&c, &["commit", "-q", "-m", "outside"]);
        git(&c, &["push", "-q", "origin", "HEAD:main"]);
        git(&c, &["rev-parse", "HEAD"])
    }

    fn record(&self, name: &str) -> BranchMeta {
        meta::read(&self.dev().git, name).unwrap().unwrap().0
    }

    fn main(&self) -> String {
        git(&self.remote, &["rev-parse", "main"])
    }

    /// (commit, kind, paths) of what `verify` has to say about path owners.
    fn verify(&self) -> Vec<(String, String, Vec<String>)> {
        let r = self.dev();
        r.fetch().unwrap();
        let checked = r.verify().unwrap().checked;
        let of =
            |c: landing::Checked| c.violations.into_iter().map(move |v| (c.landing.commit.clone(), v.kind, v.paths));
        checked.into_iter().flat_map(of).filter(|(_, k, _)| k.starts_with("owner_")).collect()
    }
}

fn toml(r: &Review) -> String {
    r.comments
        .iter()
        .map(|c| {
            let v = c.verdict.as_str();
            format!(
                "[[comment]]\ntime = {:?}\nauthor = {:?}\nverdict = {v:?}\nhead = {:?}\ntext = {:?}\n",
                c.time, c.author, c.head, c.text
            )
        })
        .collect()
}

fn blocked<T: std::fmt::Debug>(r: Result<T, MergeError>) -> Vec<Blocker> {
    match r.unwrap_err() {
        MergeError::Policy { blockers } => blockers,
        e => panic!("another refusal: {e:?}"),
    }
}

fn paths(o: &PathOwners) -> Vec<(&str, &str, bool)> {
    o.paths.iter().map(|p| (p.path.as_str(), p.change.as_str(), p.satisfied)).collect()
}

fn reasons(p: &OwnedPath) -> Vec<(&str, &str)> {
    p.stale.iter().map(|s| (s.author.as_str(), s.reason.as_str())).collect()
}

/// `TEN` with line `n` as `text`.
fn line(n: usize, text: &str) -> String {
    TEN.lines().enumerate().map(|(i, l)| if i + 1 == n { format!("{text}\n") } else { format!("{l}\n") }).collect()
}

const PAY: &str = "/pay/ ann@example.com\n";

// ---- the rules

#[test]
fn rules_are_read_from_the_last_line_that_matches() {
    let text = "\n# all of it\n*  @lead\n\n/pay/   Ann Smith <ann@example.com> bob@example.com @cid approvals=2 # money\n\
                /pay/docs/\n*.md @writer\r\n/pay/?.txt\tx@example.com\n";
    let r = Rules::parse(text, None).unwrap();
    let of = |p: &str| r.owners_of(p).map(|(o, n)| (o.join(" "), n));
    assert_eq!(of("src/x.rs"), Some(("@lead".into(), 1)), "one approval by default");
    assert_eq!(of("pay/x/y.rs"), Some(("Ann Smith <ann@example.com> bob@example.com @cid".into(), 2)));
    assert_eq!(of("pay/docs/x"), None, "nobody: not protected");
    assert_eq!(of("pay/docs/x.md"), Some(("@writer".into(), 1)));
    assert_eq!(of("pay/a.txt"), Some(("x@example.com".into(), 1)));
    assert_eq!(of("pay/ab.txt").unwrap().1, 2);
    assert_eq!(Rules::parse("", None).unwrap().owners_of("a"), None);
}

#[test]
fn codeowners_lines_stand_where_they_are_included() {
    let shared = "# GitHub's\n*.rs @rust\n/pay/ @cid @bob\n/pay/free/\n";
    let r =
        Rules::parse(&format!("*.rs @first\ninclude {CODEOWNERS} # here\n/pay/x.rs @last\n"), Some(shared)).unwrap();
    let of = |p: &str| r.owners_of(p).map(|(o, _)| o.join(" "));
    assert_eq!(of("a.rs").as_deref(), Some("@rust"));
    assert_eq!(of("pay/a.rs").as_deref(), Some("@cid @bob"));
    assert_eq!(of("pay/free/a.rs"), None);
    assert_eq!(of("pay/x.rs").as_deref(), Some("@last"));
}

#[test]
fn a_line_that_is_not_understood_is_named() {
    let here = |line: &str| {
        let e = Rules::parse(&format!("# one\n{line}\n"), Some("* @x\n")).unwrap_err();
        assert_eq!((e.file.as_str(), e.line), (PATH, 2), "{line}: {e}");
        e.message
    };
    for bad in [
        "/a @x approvals=0",
        "/a @x approvals=-1",
        "/a @x approvals=1.5",
        "/a @x approvals=",
        "/a @x approvals=+1",
        "/a @x @y approvals=3",
        "/a approvals=1",
        "/a @x approvals=1 approvals=1",
        // one person twice is one owner
        "/a @x @X approvals=2",
        "/a ann@example.com Ann <ann@example.com> approvals=2",
        "/a ann",
        "/a @",
        "/a @x,@y",
        "/a a@b@c",
        "/a <ann@example.com>",
        "/a Ann <ann>",
        "/a Ann ann@example.com",
        "!/a @x",
        "/a[bc] @x",
        "[Section] @x",
        "\\#a @x",
        "/a//b @x",
        "../a @x",
        "/ @x",
        "include other/file",
        "include",
        "include .github/CODEOWNERS more",
    ] {
        here(bad);
    }
    assert!(here("/a @org/team").contains("@org/team is a team"));
    // in the included file: its own name and line; and nothing GitHub does not know
    for bad in ["/a @org/team", "/a @x approvals=1", "/a Ann <ann@example.com>", "include .github/CODEOWNERS", "!a @x"]
    {
        let e = Rules::parse(&format!("include {CODEOWNERS}\n"), Some(&format!("* @x\n\n{bad}\n"))).unwrap_err();
        assert_eq!((e.file.as_str(), e.line), (CODEOWNERS, 3), "{bad}: {e}");
    }
    let e = Rules::parse(&format!("* @x\ninclude {CODEOWNERS}\n"), None).unwrap_err();
    assert_eq!((e.file.as_str(), e.line), (PATH, 2), "{e}");
    assert_eq!(e.to_string(), ".spruce/owners:2: .github/CODEOWNERS is not a file on main");
}

#[test]
fn codeowners_alone_protects_nothing_and_an_include_takes_mains() {
    let w = World::new("");
    w.outside(|d| write(d, CODEOWNERS, "/pay/ ann@example.com\n"));
    w.task("t1", "pay/a.txt", "x\n");
    let r = w.land("t1").unwrap();
    assert_eq!(r.path_owners, None);
    // from here on it is included; the branch's own copy says nothing about its landing
    w.outside(|d| write(d, PATH, "include .github/CODEOWNERS\n"));
    w.detach();
    w.start("t2", None);
    w.edit(|d| {
        write(d, "pay/a.txt", "y\n");
        write(d, CODEOWNERS, "# nobody\n");
    });
    let o = w.unowned("t2");
    assert_eq!((o.paths[0].path.as_str(), o.paths[0].rule.as_str()), ("pay/a.txt", ".github/CODEOWNERS:1"));
    w.review("Ann", "t2", OK);
    w.landed("t2");
}

#[test]
fn rules_that_cannot_be_used_stop_every_landing() {
    for (rules, codeowners, at) in [
        ("* @x\n/pay/ @org/team\n", None, ".spruce/owners:2: @org/team is a team"),
        ("# x\ninclude .github/CODEOWNERS\n", None, ".spruce/owners:2: .github/CODEOWNERS is not a file"),
        ("include .github/CODEOWNERS\n", Some("\n* nobody\n"), ".github/CODEOWNERS:2: nobody is not an owner"),
    ] {
        let w = World::new("");
        w.task("t1", "free.txt", "x\n");
        w.outside(|d| {
            write(d, PATH, rules);
            if let Some(c) = codeowners {
                write(d, CODEOWNERS, c);
            }
        });
        let b = w.refused(&[RULES], || w.land("t1")).remove(0);
        assert!(b.message.contains(at), "{}", b.message);
        let o = MergeOpts { override_reason: Some("now".into()), ..MergeOpts::default() };
        w.refused(&[RULES], || w.dev().branch_merge("t1", &o));
    }
    // not a file, or not text
    let w = World::new("");
    w.task("t1", "free.txt", "x\n");
    w.outside(|d| {
        std::fs::create_dir_all(d.join(".spruce")).unwrap();
        std::os::unix::fs::symlink("../free.txt", d.join(PATH)).unwrap();
    });
    assert!(w.refused(&[RULES], || w.land("t1"))[0].message.contains(".spruce/owners:1: not a regular file"));
    w.outside(|d| {
        std::fs::remove_file(d.join(PATH)).unwrap();
        std::fs::write(d.join(PATH), b"* @x\n\xff @x\n").unwrap();
    });
    assert!(w.refused(&[RULES], || w.land("t1"))[0].message.contains(".spruce/owners:2: not UTF-8"));
}

#[test]
fn a_branch_cannot_bring_rules_that_would_lock_main() {
    let w = World::new("");
    w.task("t1", PATH, "/pay/ @org/team\n");
    let b = w.refused(&[RULES], || w.land("t1")).remove(0);
    assert!(b.message.contains("t1 brings rules that cannot be used: .spruce/owners:1"), "{}", b.message);
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), [b]);
    w.put(PATH, PAY);
    w.landed("t1");
}

// ---- whose approval

#[test]
fn owners_are_known_by_identity_address_or_synced_login() {
    let w = World::new("/pay/ Ann <ann@example.com>\n/pay/b.txt bob@example.com @Cid approvals=2\n");
    w.start("t1", None);
    let head = w.edit(|d| {
        write(d, "pay/a.txt", "x\n");
        write(d, "pay/b.txt", "x\n");
    });
    // outsiders, the name without the address, the address without the name, another spelling of an address
    for who in ["Eve", "Ann <eve@example.com>", "Eve <ann@example.com>", "Bob <Bob@example.com>", "github:@cid"] {
        w.review(who, "t1", OK);
    }
    let o = w.unowned("t1");
    assert_eq!(paths(&o), [("pay/a.txt", "modified", false), ("pay/b.txt", "modified", false)]);
    assert!(o.paths.iter().all(|p| p.approved_by.is_empty() && p.stale.is_empty()), "{o:#?}");
    assert_eq!(o.paths[1].possible_approvers, ["bob@example.com", "@Cid"]);
    assert_eq!((o.paths[0].remaining, o.paths[1].remaining), (1, 2));
    // Ann for one of them; any name with Bob's address, and again under another
    w.review("Ann", "t1", OK);
    w.review("Bob", "t1", OK);
    w.review("Robert <bob@example.com>", "t1", OK);
    let o = w.unowned("t1");
    assert_eq!(paths(&o), [("pay/a.txt", "modified", true), ("pay/b.txt", "modified", false)]);
    assert_eq!(o.paths[1].approved_by, ["Robert <bob@example.com>"], "one person");
    assert_eq!((o.paths[1].remaining, o.paths[1].possible_approvers.join(" ")), (1, "@Cid".into()));
    // a login is GitHub's, in any case
    w.synced("t1", "cid", OK, &head, "2026-12-01T10:00:00.000Z");
    w.landed("t1");
}

#[test]
fn the_last_verdict_of_an_owner_counts() {
    let w = World::new("/pay/ ann@example.com @cid\n");
    let head = w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    w.review("Ann", "t1", NO);
    // Eve ends the request, as before; that is not Ann's approval
    w.review("Eve", "t1", OK);
    branch::ready(&w.dev(), false).unwrap();
    assert!(w.unowned("t1").paths[0].approved_by.is_empty());
    w.review("Ann", "t1", OK);
    w.review("Ann", "t1", WORDS);
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), [], "a comment changes nothing");
    // a request at a later commit takes back the approval of the earlier one, though the file is as it was
    w.put("free.txt", "x\n");
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), []);
    w.review("Ann", "t1", NO);
    w.put("free.txt", "y\n");
    assert!(w.unowned("t1").paths[0].approved_by.is_empty());
    // reviews from GitHub go by their time: an old approval that a sync brings late is not the last word
    w.synced("t1", "cid", NO, &head, "2026-12-01T10:05:00.000Z");
    w.synced("t1", "cid", OK, &head, "2026-12-01T10:01:00.000Z");
    assert!(w.unowned("t1").paths[0].approved_by.is_empty());
    w.synced("t1", "cid", OK, &head, "2026-12-01T10:09:00.000Z");
    w.landed("t1");
}

#[test]
fn one_approval_serves_the_general_threshold_too_and_both_count() {
    let w = World::with(2, PAY);
    w.task("t1", "pay/a.txt", "x\n");
    let found = w.refused(&[APPROVALS, OWNERS], || w.land("t1"));
    assert!(found[0].path_owners.is_none() && found[1].path_owners.is_some());
    assert_eq!((found[1].approvals, found[1].required_approvals), (0, 2));
    w.review("Ann", "t1", OK);
    assert_eq!(w.refused(&[APPROVALS], || w.land("t1"))[0].approvals, 1);
    w.review("Eve", "t1", OK);
    // the general one is for the head, as it was; Ann's holds for her file
    w.put("free.txt", "x\n");
    w.refused(&[APPROVALS], || w.land("t1"));
    w.review("Eve", "t1", OK);
    w.review("Dan", "t1", OK);
    w.landed("t1");

    let w = World::with(1, PAY);
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Eve", "t1", OK);
    w.unowned("t1");
}

// ---- which changes

#[test]
fn every_kind_of_change_is_seen() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let w = World::new("/pay/ ann@example.com\n/new/ bob@example.com\n");
    let main = w.outside(|d| {
        for f in ["mode", "type", "gone", "moved", "out"] {
            write(d, &format!("pay/{f}"), &format!("{f}\n{TEN}"));
        }
        write(d, "in", &format!("in\n{TEN}"));
    });
    w.start("t1", None);
    assert_eq!(w.dev().head().unwrap(), main);
    w.edit(|d| {
        let pay = d.join("pay");
        write(d, "pay/added", "x\n");
        write(d, "pay/a.txt", "x\n");
        std::fs::set_permissions(pay.join("mode"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_file(pay.join("type")).unwrap();
        symlink("a.txt", pay.join("type")).unwrap();
        std::fs::remove_file(pay.join("gone")).unwrap();
        // to another owner, to nobody, from nobody
        std::fs::create_dir_all(d.join("new")).unwrap();
        std::fs::rename(pay.join("moved"), d.join("new/moved")).unwrap();
        std::fs::rename(pay.join("out"), d.join("out")).unwrap();
        std::fs::rename(d.join("in"), d.join("new/in")).unwrap();
    });
    let all = [
        ("new/in", "added"),
        ("new/moved", "added"),
        ("pay/a.txt", "modified"),
        ("pay/added", "added"),
        ("pay/gone", "deleted"),
        ("pay/mode", "mode_changed"),
        ("pay/moved", "deleted"),
        ("pay/out", "deleted"),
        ("pay/type", "type_changed"),
    ];
    let with = |ann: bool, bob: bool| -> Vec<(&str, &str, bool)> {
        all.iter().map(|(p, c)| (*p, *c, if p.starts_with("new/") { bob } else { ann })).collect()
    };
    assert_eq!(paths(&w.unowned("t1")), with(false, false));
    w.review("Ann", "t1", OK);
    assert_eq!(paths(&w.unowned("t1")), with(true, false));
    w.review("Bob", "t1", OK);
    let r = w.land("t1").unwrap();
    assert_eq!(paths(r.path_owners.as_ref().unwrap()), with(true, true));
    assert_eq!(w.verify(), []);
}

#[test]
fn a_submodule_is_a_folder_of_its_owner() {
    let w = World::new("/lib/ ann@example.com\n");
    let link = |d: &Path, id: &str| git(d, &["update-index", "--add", "--cacheinfo", &format!("160000,{id},lib")]);
    let c = w.root.join("outside");
    git(&w.root, &["clone", "-q", w.remote.to_str().unwrap(), "outside"]);
    link(&c, &"1".repeat(40));
    git(&c, &["commit", "-q", "-m", "submodule"]);
    git(&c, &["push", "-q", "origin", "HEAD:main"]);
    // another commit of it
    w.start("t1", None);
    link(&w.dir, &"2".repeat(40));
    git(&w.dir, &["commit", "-q", "-m", "newer"]);
    work::push(&w.dev(), false).unwrap();
    branch::ready(&w.dev(), false).unwrap();
    assert_eq!(paths(&w.unowned("t1")), [("lib", "modified", false)]);
    w.review("Ann", "t1", OK);
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), []);
    // a file in its place
    let _ = std::fs::remove_dir(w.dir.join("lib"));
    w.put("lib", "x\n");
    assert_eq!(paths(&w.unowned("t1")), [("lib", "type_changed", false)]);
}

#[test]
fn rules_a_branch_changes_are_for_the_next_landing() {
    let w = World::new("/pay/ ann@example.com\n/.spruce/ bob@example.com\n");
    w.start("t1", None);
    w.edit(|d| {
        write(d, PATH, "/free.txt eve@example.com\n");
        write(d, "pay/a.txt", "x\n");
        write(d, "free.txt", "x\n");
    });
    // the rules it takes away hold for it, the one it adds does not
    assert_eq!(paths(&w.unowned("t1")), [(PATH, "modified", false), ("pay/a.txt", "modified", false)]);
    w.review("Ann", "t1", OK);
    w.review("Bob", "t1", OK);
    w.landed("t1");
    w.detach();
    w.task("t2", "pay/a.txt", "y\n");
    w.landed("t2");
    w.detach();
    w.task("t3", "free.txt", "y\n");
    assert_eq!(paths(&w.unowned("t3")), [("free.txt", "modified", false)]);
}

#[test]
fn a_main_that_moves_is_asked_again() {
    let w = World::new("");
    w.task("t1", "pay/a.txt", "x\n");
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), []);
    w.outside(|d| write(d, PATH, PAY));
    w.unowned("t1");
    // and when it moves during the landing itself: the first attempt found no rules
    let w = World::new("");
    w.task("t1", "pay/a.txt", "x\n");
    let before = w.main();
    let strict = w.outside(|d| write(d, PATH, PAY));
    git(&w.remote, &["update-ref", "refs/heads/main", &before]);
    move_during_push(&w, "refs/heads/main", &strict);
    let found = blocked(w.land("t1"));
    assert!(w.root.join("raced").exists());
    assert_eq!((found.len(), found[0].kind, w.main()), (1, OWNERS, strict));
    assert_eq!(w.record("t1").status, Status::Open);
}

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

#[test]
fn an_approval_taken_back_during_the_landing_stops_it() {
    const T1: &str = "refs/spruce/branches/t1";
    let w = World::new("/pay/ ann@example.com\n");
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    let (main, before) = (w.main(), git(&w.remote, &["rev-parse", T1]));
    w.review("Ann", "t1", NO);
    w.review("Eve", "t1", OK);
    branch::ready(&w.dev(), false).unwrap();
    let after = git(&w.remote, &["rev-parse", T1]);
    for d in [&w.remote, &w.dir] {
        git(d, &["update-ref", T1, &before]);
    }
    move_during_push(&w, T1, &after);
    let found = blocked(w.land("t1"));
    assert!(w.root.join("raced").exists());
    assert_eq!((found.len(), found[0].kind, w.main()), (1, OWNERS, main));
}

// ---- what an approval is for

#[test]
fn an_approval_lasts_until_the_file_changes() {
    let w = World::new(PAY);
    let first = w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    w.put("free.txt", "x\n");
    assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), [], "another file");
    w.put("pay/b.txt", "x\n");
    let o = w.unowned("t1");
    assert_eq!(paths(&o), [("pay/a.txt", "modified", true), ("pay/b.txt", "modified", false)]);
    assert_eq!(reasons(&o.paths[1]), [("Ann <ann@example.com>", "not_in_review")]);
    assert_eq!(o.paths[1].stale[0].head, first);
    w.put("pay/a.txt", "y\n");
    let o = w.unowned("t1");
    assert_eq!(reasons(&o.paths[0]), [("Ann <ann@example.com>", "changed_since")]);
    // only its mode
    w.review("Ann", "t1", OK);
    w.edit(|d| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.join("pay/a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    assert_eq!(paths(&w.unowned("t1")), [("pay/a.txt", "modified", false), ("pay/b.txt", "modified", true)]);
    w.review("Ann", "t1", OK);
    w.landed("t1");
}

#[test]
fn another_result_of_the_merge_needs_another_approval() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", &line(1, "branch"));
    w.review("Ann", "t1", OK);
    // main moves elsewhere: the file that lands is the one she saw
    w.outside(|d| write(d, "free.txt", "x\n"));
    assert_eq!(w.land_dry("t1").unwrap().path_owners.unwrap().paths[0].approved_by, ["Ann <ann@example.com>"]);
    // main changes the same file at another place: git merges both, and nobody has seen that
    w.outside(|d| write(d, "pay/a.txt", &line(10, "main")));
    let o = w.unowned("t1");
    assert_eq!(reasons(&o.paths[0]), [("Ann <ann@example.com>", "changed_since")]);
    work::pull(&w.dev(), false, false).unwrap();
    work::push(&w.dev(), false).unwrap();
    branch::ready(&w.dev(), false).unwrap();
    w.unowned("t1");
    w.review("Ann", "t1", OK);
    w.landed("t1");
    assert_eq!(w.verify().len(), 0);
}

impl World {
    fn land_dry(&self, name: &str) -> Result<Merged, MergeError> {
        let before = self.refs();
        let r = self.dev().branch_merge(name, &MergeOpts { dry_run: true, ..MergeOpts::default() });
        assert_eq!(self.refs(), before, "a preview moves nothing");
        r
    }
}

#[test]
fn a_file_that_was_not_there_is_not_a_deletion_someone_approved() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    // main gets a file after that, and the branch takes main in and deletes it: at the reviewed commit it is missing too
    w.outside(|d| write(d, "pay/c.txt", TEN));
    work::pull(&w.dev(), false, false).unwrap();
    w.edit(|d| std::fs::remove_file(d.join("pay/c.txt")).unwrap());
    let o = w.unowned("t1");
    assert_eq!(paths(&o), [("pay/a.txt", "modified", true), ("pay/c.txt", "deleted", false)]);
    assert_eq!(reasons(&o.paths[1]), [("Ann <ann@example.com>", "not_in_review")]);
    // a deletion she saw stays approved
    w.review("Ann", "t1", OK);
    w.put("free.txt", "x\n");
    w.landed("t1");
}

#[test]
fn taking_back_what_main_did_was_not_in_the_review() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    // at the reviewed commit pay/b.txt is as before; main changes it, and the branch puts the old one back
    w.outside(|d| write(d, "pay/b.txt", "main\n"));
    work::pull(&w.dev(), false, false).unwrap();
    w.put("pay/b.txt", TEN);
    let o = w.unowned("t1");
    assert_eq!(paths(&o), [("pay/a.txt", "modified", true), ("pay/b.txt", "modified", false)]);
    assert_eq!(reasons(&o.paths[1]), [("Ann <ann@example.com>", "not_in_review")]);
}

#[test]
fn a_review_that_cannot_be_checked_does_not_count() {
    let w = World::new("/pay/ @cid\n");
    let head = w.task("t1", "pay/a.txt", "x\n");
    // a commit of the pull request this clone does not have; something that is no commit id
    for odd in ["1".repeat(40), "--all".into(), git(&w.dir, &["rev-parse", "HEAD^{tree}"])] {
        w.synced("t1", "cid", OK, &odd, "2026-12-01T10:00:00.000Z");
        let o = w.unowned("t1");
        assert_eq!(reasons(&o.paths[0]), [("github:@cid", "unverifiable")], "{odd}");
    }
    w.synced("t1", "cid", OK, &head, "2026-12-01T10:01:00.000Z");
    w.landed("t1");
}

// ---- every way to land

#[test]
fn every_way_to_land_asks_the_owners() {
    for safe in [false, true] {
        let w = World::new(PAY).safe(safe);
        let head = w.task("t1", "pay/a.txt", "x\n");
        let at = MergeOpts { head: Some(head.clone()), ..MergeOpts::default() };
        let dry = MergeOpts { dry_run: true, ..MergeOpts::default() };
        let offline = MergeOpts { offline: true, ..dry.clone() };
        let ways = |want: &[BlockerKind]| {
            let found = w.refused(want, || w.land("t1"));
            for o in [&at, &dry, &offline] {
                assert_eq!(w.refused(want, || w.dev().branch_merge("t1", o)), found, "safe {safe}: {o:?}");
            }
            let cli =
                |o: &MergeOpts| merge::merge_in(&w.dev(), "t1".into(), o).map(|o| o.data).map_err(MergeError::from);
            assert_eq!(w.refused(want, || cli(&MergeOpts::default())), found);
            assert_eq!(w.refused(want, || cli(&dry)), found);
            let stack = || merge::merge_stack(&w.dev(), "t1".into()).map(|o| o.data).map_err(MergeError::from);
            assert_eq!(w.refused(want, stack), found);
            assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), found);
            assert_eq!(w.dev().merge_blockers("t1", Some(&head)).unwrap(), found);
            found
        };
        let b = ways(&[OWNERS]).remove(0);
        assert_eq!((b.branch.as_str(), b.head.as_str()), ("t1", head.as_str()));
        assert_eq!(b.message, "t1 lacks approvals of path owners for pay/a.txt (1 more from ann@example.com)");
        assert_eq!(b.next, ["spruce review t1 --approve   # by an owner"]);
        let e = merge::merge_in(&w.dev(), "t1".into(), &MergeOpts::default()).map(|o| o.data).unwrap_err();
        assert_eq!((e.slug.as_str(), e.code()), (policy::SLUG, 9));
        assert_eq!(e.data["blockers"][0]["kind"], "missing_owner_approvals", "{}", e.data);
        assert_eq!(e.data["blockers"][0]["path_owners"]["paths"][0]["remaining"], 1, "{}", e.data);
        // with everything else there is
        branch::ready(&w.dev(), true).unwrap();
        ways(&[NOT_READY, OWNERS]);
        branch::ready(&w.dev(), false).unwrap();

        w.review("Ann", "t1", OK);
        assert_eq!(w.dev().merge_blockers("t1", None).unwrap(), []);
        for o in [&dry, &offline] {
            assert!(w.dev().branch_merge("t1", o).unwrap().path_owners.unwrap().satisfied);
        }
        let r = w.dev().branch_merge("t1", &at).unwrap();
        assert_eq!(w.main(), r.commit.unwrap(), "safe {safe}");
    }
}

#[test]
fn a_reason_does_not_get_past_the_owners() {
    let w = World::with(1, PAY);
    w.start("t1", None);
    write(&w.dir, "pay/a.txt", "x\n");
    work::commit(&w.dev(), vec![], true, false).unwrap();
    let over = |dry_run| MergeOpts { dry_run, override_reason: Some("now".into()), ..MergeOpts::default() };
    for dry_run in [false, true] {
        w.refused(&[OWNERS], || w.dev().branch_merge("t1", &over(dry_run)));
    }
    let stack = || merge::merge_stack_with(&w.dev(), "t1".into(), Some("now".into())).map(|o| o.data);
    w.refused(&[OWNERS], || stack().map_err(MergeError::from));
    w.review("Ann", "t1", OK);
    let r = w.dev().branch_merge("t1", &over(false)).unwrap();
    assert_eq!(r.policy_override.unwrap().bypassed, ["not_ready"], "the owner's approval was enough for the other");
    assert_eq!(w.verify(), []);
}

#[test]
fn a_local_main_asks_the_same() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, repo) = train_world(tmp.path(), &["task"]);
    let local = || MergeOpts { local_only: true, ..MergeOpts::default() };
    let main = git(&work, &["rev-parse", "main"]);
    let found = blocked(repo.branch_merge("task", &local()));
    assert_eq!((found[0].kind, found.len()), (OWNERS, 1));
    assert_eq!(git(&work, &["rev-parse", "main"]), main);
    review::add(&open(&work, "Ann"), "task", OK, "").unwrap();
    let r = repo.branch_merge("task", &local()).unwrap();
    assert_eq!(r.commit.unwrap(), git(&work, &["rev-parse", "main"]));
    let v = repo.verify().unwrap();
    assert_eq!(v.violations, 0, "{v:#?}");
}

#[test]
fn a_conflict_is_told_as_one() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", "branch\n");
    w.outside(|d| write(d, "pay/a.txt", "main\n"));
    assert_eq!(w.land("t1").unwrap_err().slug(), "conflict");
    // who lands by itself hears that nobody can tell yet
    let b = w.dev().merge_blockers("t1", None).unwrap().remove(0);
    assert_eq!((b.kind, b.next[0].as_str()), (OWNERS, "spruce pull   # on t1"));
    assert!(b.message.contains("cannot be told") && b.message.contains("pay/a.txt"), "{}", b.message);
}

// ---- stacks

fn stack_of(w: &World, name: &str) -> Result<serde_json::Value, MergeError> {
    merge::merge_stack(&w.dev(), name.into()).map(|o| o.data).map_err(MergeError::from)
}

#[test]
fn a_stack_lands_only_when_the_owners_of_its_top_agree() {
    for safe in [false, true] {
        let w = World::new(PAY).safe(safe);
        w.task("p", "free.txt", "p\n");
        w.start("c", Some("p"));
        w.put("pay/a.txt", "c\n");
        let b = w.refused(&[OWNERS], || stack_of(&w, "c")).remove(0);
        assert_eq!(b.branch, "c", "safe {safe}");
        assert_eq!(w.record("p").status, Status::Open);
        assert_eq!(w.dev().merge_blockers("c", None).unwrap(), [b]);
        w.review("Ann", "c", OK);
        let main = w.main();
        let v = stack_of(&w, "c").unwrap();
        assert_eq!(v["merged"], serde_json::json!(["p", "c"]));
        assert_eq!(v["landings"][1]["path_owners"]["paths"][0]["path"], "pay/a.txt", "{v:#}");
        assert_eq!(git(&w.remote, &["rev-list", "--count", &format!("{main}..main")]), "2");
        assert_eq!(w.verify(), []);
    }
}

#[test]
fn the_top_of_a_stack_goes_by_the_rules_its_bottom_brings() {
    let w = World::new("");
    w.task("p", PATH, PAY);
    w.start("c", Some("p"));
    w.put("pay/a.txt", "c\n");
    assert_eq!(w.refused(&[OWNERS], || stack_of(&w, "c"))[0].branch, "c");
    // rules nobody can use, in the middle
    w.switch("p");
    w.put(PATH, "/pay/ @org/team\n");
    assert_eq!(w.refused(&[RULES], || w.land("p"))[0].branch, "p");
}

#[test]
fn a_conflict_inside_a_protected_stack_stops_it_whole() {
    let w = World::new(PAY);
    w.task("p", "other.txt", "p\n");
    w.start("c", Some("p"));
    w.put("free.txt", "c\n");
    w.outside(|d| write(d, "free.txt", "main\n"));
    let before = w.refs();
    assert_eq!(stack_of(&w, "c").unwrap_err().slug(), "conflict");
    assert_eq!(w.refs(), before);
}

#[test]
fn a_review_of_a_stacked_branch_is_about_its_own_changes() {
    let w = World::new("/pay/ ann@example.com\n");
    w.task("p", "pay/a.txt", "p\n");
    w.start("c", Some("p"));
    w.put("free.txt", "c\n");
    // Ann looks at c, where pay/a.txt is only p's
    w.review("Ann", "c", OK);
    assert_eq!(w.refused(&[OWNERS], || stack_of(&w, "c"))[0].branch, "p");
    w.review("Ann", "p", OK);
    w.switch("p");
    w.landed("p");
    // main goes on from there, and c puts p's version back
    w.outside(|d| write(d, "pay/a.txt", "main\n"));
    w.switch("c");
    work::pull(&w.dev(), false, false).unwrap();
    w.put("pay/a.txt", "p\n");
    let o = w.unowned("c");
    assert_eq!(reasons(&o.paths[0]), [("Ann <ann@example.com>", "not_in_review")]);
}

// ---- what is shown

#[test]
fn status_tells_before_ready_what_is_needed() {
    let w = World::new("/pay/ ann@example.com bob@example.com\n/pay/b.txt cid@example.com\n");
    w.start("t1", None);
    assert_eq!(work::status(&w.dev()).unwrap().data["path_owners"]["paths"], serde_json::json!([]));
    for f in ["pay/a.txt", "pay/b.txt"] {
        write(&w.dir, f, "x\n");
    }
    work::commit(&w.dev(), vec![], true, false).unwrap();
    w.review("Cid", "t1", OK);
    let s = work::status(&w.dev()).unwrap();
    assert_eq!(s.data["ready"], false);
    let o = &s.data["path_owners"];
    assert_eq!((&o["satisfied"], &o["error"]), (&false.into(), &serde_json::Value::Null));
    assert_eq!(o["approve_with"], "spruce review t1 --approve");
    assert_eq!((&o["paths"][0]["satisfied"], &o["paths"][1]["satisfied"]), (&false.into(), &true.into()), "{o:#}");
    for part in [
        "path owners: 1 of 2 protected file(s) approved",
        "!  pay/a.txt: 0 of 1, 1 more from any of ann@example.com, bob@example.com (.spruce/owners:1 /pay/)",
        "ok pay/b.txt: 1 of 1, approved by Cid <cid@example.com>",
        "an owner approves with: spruce review t1 --approve",
    ] {
        assert!(s.human.contains(part), "{part}: {}", s.human);
    }
    assert!(!s.human.contains("override"), "{}", s.human);
    let ready = branch::ready(&w.dev(), false).unwrap();
    assert_eq!(ready.next, ["spruce review t1 --approve   # by an owner"]);
    let w = World::new("");
    w.task("t1", "pay/a.txt", "x\n");
    assert!(work::status(&w.dev()).unwrap().data["path_owners"].is_null());
}

// ---- what has landed

#[test]
fn a_landing_names_the_reviews_it_went_by() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    let evidence = git(&w.remote, &["rev-parse", "refs/spruce/branches/t1"]);
    let c = w.landed("t1");
    assert!(!git(&w.remote, &["for-each-ref", "refs/heads"]).contains("t1"), "the branch is gone");
    assert_eq!(w.record("t1").landed_review.as_ref(), Some(&evidence));
    assert_eq!(w.dev().log(Some(1)).unwrap()[0].review.as_ref(), Some(&evidence));
    assert!(git(&w.remote, &["log", "-1", "--format=%B", &c]).contains(&format!("{}: {evidence}", landing::REVIEW)));
    assert_eq!(w.verify(), []);
    // a landing of nothing protected names none
    w.detach();
    w.task("t2", "free.txt", "x\n");
    w.landed("t2");
    assert_eq!((w.record("t2").landed_review, w.dev().log(Some(1)).unwrap()[0].review.clone()), (None, None));
    // the rules that come later are not for what is there; neither is a clone that has only the remote
    w.outside(|d| write(d, PATH, "* eve@example.com approvals=1\n"));
    let fresh = w.root.join("fresh");
    setup::clone(w.remote.to_string_lossy().into(), fresh.clone(), opts("Eve")).unwrap();
    let v = Repo::open(&fresh, opts("Eve")).unwrap().verify().unwrap();
    let kinds: Vec<&str> = v.checked.iter().flat_map(|c| &c.violations).map(|v| v.kind.as_str()).collect();
    assert_eq!(kinds, ["no_trailers"], "only the rules that came with plain git: {v:#?}");
}

/// `name` landed by hand: its files on main, with the trailers of a landing and `more`.
fn by_hand(w: &World, name: &str, more: &str) -> String {
    let m = w.record(name);
    let main = w.main();
    let msg = format!("{}\n\n{}{more}", m.description, meta::trailers(&m));
    let (tree, _) = (git(&w.dir, &["rev-parse", &format!("{}^{{tree}}", m.head)]), ());
    let c = git(&w.dir, &["commit-tree", &tree, "-p", &main, "-m", &msg]);
    git(&w.dir, &["push", "-q", "origin", &format!("{c}:refs/heads/main")]);
    c
}

#[test]
fn verify_names_what_went_round_the_owners() {
    let w = World::new(PAY);
    // so that everything after it is checked
    w.task("t0", "free.txt", "x\n");
    w.landed("t0");
    w.detach();
    let kind = |k: &str, c: &str, p: &[&str]| (c.to_string(), k.to_string(), p.iter().map(|p| p.to_string()).collect());

    // plain git: with nothing of spruce, and as a landing that names no reviews; approvals that come later do not help
    let plain = w.outside(|d| write(d, "pay/b.txt", "plain\n"));
    let free = w.outside(|d| write(d, "free.txt", "plain\n"));
    let missing = kind("owner_evidence_missing", &plain, &["pay/b.txt"]);
    assert_eq!(w.verify(), std::slice::from_ref(&missing), "not {free}");
    w.task("t1", "pay/a.txt", "x\n");
    let c1 = by_hand(&w, "t1", "");
    let r = w.dev();
    r.branch_merged("t1", &c1, None).unwrap();
    assert_eq!(w.record("t1").landed_review, None, "registered, not judged");
    let first = kind("owner_evidence_missing", &c1, &["pay/a.txt"]);
    assert_eq!(w.verify(), [first.clone(), missing.clone()]);
    let words = |w: &World| review::add(&w.by("Ann"), "t1", WORDS, "fine by me");
    words(&w).unwrap();
    assert_eq!(w.verify(), [first.clone(), missing.clone()]);

    // reviews that lack the approval, also when it is given afterwards
    w.detach();
    w.task("t2", "pay/a.txt", "y\n");
    let review = |n: &str| git(&w.remote, &["rev-parse", &format!("refs/spruce/branches/{n}")]);
    let c2 = by_hand(&w, "t2", &format!("Spruce-Review: {}\n", review("t2")));
    w.review("Ann", "t2", OK);
    w.dev().branch_merged("t2", &c2, None).unwrap();
    assert_eq!(w.verify()[0], kind("owner_approvals_missing", &c2, &["pay/a.txt"]));

    // a program that lands by itself, asks first and names the reviews
    w.detach();
    w.task("t3", "pay/a.txt", "z\n");
    w.review("Ann", "t3", OK);
    assert_eq!(w.dev().merge_blockers("t3", None).unwrap(), []);
    let seen = w.verify();
    let c3 = by_hand(&w, "t3", &format!("Spruce-Review: {}\n", review("t3")));
    w.dev().branch_merged("t3", &c3, None).unwrap();
    assert_eq!(w.verify(), seen);

    // the reviews of another branch, something made up, a commit of the code
    let made_up = git(&w.dir, &["rev-parse", "HEAD"]);
    for (n, r) in [("t4", review("t3")), ("t5", "f".repeat(40)), ("t6", made_up), ("t7", "HEAD".into())] {
        w.detach();
        w.task(n, "pay/a.txt", &format!("{n}\n"));
        let c = by_hand(&w, n, &format!("Spruce-Review: {r}\n"));
        w.dev().branch_merged(n, &c, None).unwrap();
        assert_eq!(w.verify()[0], kind("owner_evidence_missing", &c, &["pay/a.txt"]), "{n}");
    }

    // reviewed and accepted, as everything else
    let e = w.dev().verify().unwrap();
    let texts: Vec<&str> = e.checked.iter().flat_map(|c| &c.violations).map(|v| v.message.as_str()).collect();
    assert!(texts.iter().any(|t| t.starts_with("pay/b.txt: ")), "{texts:#?}");
    let entry = format!("[[accept]]\ncommit = \"{c2}\"\nreason = \"seen\"\nkinds = [\"owner_approvals_missing\"]\n");
    // (not when the exception itself came round spruce)
    w.outside(|d| write(d, ".spruce/verify.toml", &entry));
    w.dev().fetch().unwrap();
    let v = w.dev().verify().unwrap();
    assert_eq!((v.accepted, v.warnings[0].kind.as_str()), (0, "policy_not_trusted"));
    w.detach();
    w.task("accept", ".spruce/verify.toml", &format!("# seen by Dev\n{entry}"));
    w.landed("accept");
    let v = w.dev().verify().unwrap();
    assert_eq!((v.accepted, v.warnings.len()), (1, 0));
}

#[test]
fn verify_goes_by_the_rules_of_each_landing() {
    let w = World::new("");
    // before there are any
    w.task("t1", "pay/a.txt", "1\n");
    w.landed("t1");
    w.detach();
    w.task("t2", PATH, PAY);
    w.landed("t2");
    w.detach();
    w.task("t3", "pay/a.txt", "3\n");
    w.review("Ann", "t3", OK);
    w.landed("t3");
    // now they are Bob's, then nobody's; what Ann approved stays approved
    for (n, rules) in [("t4", "/pay/ bob@example.com\n"), ("t5", "# none\n")] {
        w.detach();
        w.task(n, PATH, rules);
        w.landed(n);
    }
    assert_eq!(w.verify(), []);
    let v = w.dev().verify().unwrap();
    assert_eq!((v.violations, v.checked.len()), (0, 5), "{v:#?}");
    // a time with rules nobody can use
    let bad = w.outside(|d| write(d, PATH, "nothing here\n"));
    assert_eq!(w.verify(), []);
    let c = w.outside(|d| write(d, "free.txt", "x\n"));
    let fix = w.outside(|d| write(d, PATH, PAY));
    let found = w.verify();
    assert_eq!(found.iter().map(|(c, ..)| c.as_str()).collect::<Vec<_>>(), [&fix, &c], "not {bad}");
    assert!(found.iter().all(|(_, k, _)| k == "owner_rules_invalid"));
    assert_eq!(found[1].2, ["free.txt"]);
}

#[test]
fn verify_without_the_metadata_says_so() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    let c = w.landed("t1");
    w.detach();
    for d in [&w.remote, &w.dir] {
        git(d, &["update-ref", "-d", "refs/spruce/branches/t1"]);
    }
    assert_eq!(w.verify(), [(c, "owner_evidence_missing".into(), vec!["pay/a.txt".into()])]);
}

#[test]
fn undoing_a_protected_landing_is_a_task_for_its_owners() {
    let w = World::new(PAY);
    w.task("t1", "pay/a.txt", "x\n");
    w.review("Ann", "t1", OK);
    let c = w.landed("t1");
    let before = w.refs();
    let e = oplog::undo(&w.dev(), None, false).map(|o| o.data).unwrap_err();
    assert_eq!((e.slug.as_str(), e.code()), (policy::SLUG, 9), "{}", e.message);
    assert_eq!(e.next, [format!("spruce revert {}", &c[..10])]);
    assert_eq!(w.refs(), before);
    w.detach();
    w.task("t2", "free.txt", "x\n");
    w.landed("t2");
    oplog::undo(&w.dev(), None, false).unwrap();
    assert_eq!(w.verify(), []);
}

// ---- a program that lands by itself

fn open(work: &Path, who: &str) -> Repo {
    Repo::open(work, Options { main: Some(Main::Local("main".into())), ..opts(who) }).unwrap()
}

/// The way CM works: main is a local branch, a bare remote holds the branches and their records. Each of `names` is
/// adopted and ready, and changes `pay/<name>`.
fn train_world(tmp: &Path, names: &[&str]) -> (PathBuf, Repo) {
    let (remote, work) = (tmp.join("remote.git"), tmp.join("work"));
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    write(&work, PATH, PAY);
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "start"]);
    git(&work, &["remote", "add", "origin", &remote.to_string_lossy()]);
    github::make_private(&work);
    git(&work, &["push", "-q", "origin", "main"]);
    let repo = open(&work, "CM");
    for name in names {
        git(&work, &["switch", "-q", "-c", name, "main"]);
        write(&work, &format!("pay/{name}"), "1\n");
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", &format!("{name} work")]);
        git(&work, &["switch", "-q", "--detach", "main"]);
        let description = format!("Do {name}");
        let a = spruce_vcs_core::Adopt { name: name.to_string(), description, push: true, ..Default::default() };
        repo.branch_adopt(a).unwrap();
        repo.branch_ready(name, Some(&git(&work, &["rev-parse", name])), None).unwrap();
    }
    (work, repo)
}

#[test]
fn a_train_asks_first_and_verify_tells_when_it_did_not() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, repo) = train_world(tmp.path(), &["one", "two"]);
    review::add(&open(&work, "Ann"), "one", OK, "").unwrap();
    assert_eq!(repo.merge_blockers("one", None).unwrap(), []);
    assert_eq!(repo.merge_blockers("two", None).unwrap()[0].kind, OWNERS);
    let merge = |name: &str, more: &str| {
        let main = git(&work, &["rev-parse", "main"]);
        git(&work, &["switch", "-q", "--detach", "main"]);
        let msg = format!("Merge {name}\n\n{}{more}Committed-By: CM", meta::trailers(&repo.branch(name).unwrap()));
        git(&work, &["merge", "-q", "--no-ff", "-m", &msg, name]);
        let top = git(&work, &["rev-parse", "HEAD"]);
        let up = RefUpdate { src: Some(top.clone()), dst: "refs/heads/main".into(), expect: Some(main) };
        repo.update_local(&[up]).unwrap();
        repo.branch_merged(name, &top, None).unwrap();
        top
    };
    merge("one", &format!("Spruce-Review: {}\n", git(&work, &["rev-parse", "refs/spruce/branches/one"])));
    let two = merge("two", "");
    let v = repo.verify().unwrap();
    let found: Vec<_> = v.checked.iter().flat_map(|c| c.violations.iter().map(|v| (&c.landing.commit, v))).collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!((found[0].0, found[0].1.kind.as_str()), (&two, "owner_evidence_missing"));
    assert_eq!(found[0].1.paths, ["pay/two"]);
}
