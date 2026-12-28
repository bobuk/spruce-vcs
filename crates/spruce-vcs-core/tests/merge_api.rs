//! `Repo::branch_merge`: the landing a program makes through the library, with its options (a given head, the main
//! and tree it must land on, a landing with no network, no auto-pull, more trailers) and its typed errors.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use spruce_vcs_core::meta::{self, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Adopt, Identity, Main, MergeError, MergeOpts, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;

fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("PATH".into(), github::path_with_gh()),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ("GIT_AUTHOR_NAME".into(), "Tester".into()),
        ("GIT_AUTHOR_EMAIL".into(), "tester@example.com".into()),
        ("GIT_COMMITTER_NAME".into(), "Tester".into()),
        ("GIT_COMMITTER_EMAIL".into(), "tester@example.com".into()),
    ]
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).envs(isolated()).output().unwrap();
    assert!(out.status.success(), "git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn opts() -> Options {
    Options {
        identity: Some(Identity { name: "CM".into(), email: "cm@example.com".into(), signing_key: None }),
        git_env: isolated(),
        main: Some(Main::Local("main".into())),
        ..Options::default()
    }
}

/// Commit `file` = `text` on a new local branch `name` made from `from` (not pushed); back on detached main.
fn branch(work: &Path, name: &str, from: &str, file: &str, text: &str) -> String {
    git(work, &["switch", "-q", "-c", name, from]);
    std::fs::write(work.join(file), text).unwrap();
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "-m", &format!("{name} work")]);
    let head = git(work, &["rev-parse", "HEAD"]);
    git(work, &["switch", "-q", "--detach", "main"]);
    head
}

/// The way CM works: main is a local branch of the clone, a bare remote beside it; branch `task` (one commit,
/// `b.txt`) is local only, adopted without a push. Returns the clone and the remote.
fn world(tmp: &Path) -> (PathBuf, PathBuf, Repo) {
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
    git(&work, &["fetch", "-q", "origin"]);
    branch(&work, "task", "main", "b.txt", "b\n");
    let repo = Repo::open(&work, opts()).unwrap();
    repo.branch_adopt(Adopt { name: "task".into(), description: "Do the task".into(), ..Adopt::default() }).unwrap();
    ready(&repo, "task");
    (work, remote, repo)
}

/// Main moves on by a commit of its own (`file` = `text`); returns the new main.
fn move_main(work: &Path, file: &str, text: &str) -> String {
    git(work, &["switch", "-q", "main"]);
    std::fs::write(work.join(file), text).unwrap();
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "-m", "main moves"]);
    git(work, &["switch", "-q", "--detach", "main"]);
    git(work, &["rev-parse", "main"])
}

/// `name` marked ready at its local head, in this clone only (the policy asks for it; no network, nothing published).
fn ready(repo: &Repo, name: &str) {
    let (mut m, old) = meta::read(&repo.git, name).unwrap().unwrap();
    let head = repo.local_head(name).unwrap();
    m.ready_head = Some(head.clone());
    let new = meta::write(&repo.git, &m, &[old.clone(), head], "ready").unwrap();
    let up = RefUpdate { src: Some(new), dst: meta::meta_ref(name), expect: Some(old) };
    repo.update_local(&[up]).unwrap();
}

fn local() -> MergeOpts {
    MergeOpts { local_only: true, ..MergeOpts::default() }
}

#[test]
fn dry_run_returns_main_head_tree_and_structural() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = world(tmp.path());
    let main = git(&work, &["rev-parse", "main"]);
    let head = git(&work, &["rev-parse", "task"]);
    let r = repo.branch_merge("task", &MergeOpts { dry_run: true, ..local() }).unwrap();
    assert_eq!(r.commit, None);
    assert_eq!((r.main_before.as_str(), r.head.as_str()), (main.as_str(), head.as_str()));
    assert_eq!(r.tree, git(&work, &["rev-parse", "task^{tree}"]), "task is main plus b.txt");
    assert!(r.structural.is_empty());
    assert_eq!(git(&work, &["rev-parse", "main"]), main, "a dry run writes nothing");
    // the CLI's JSON carries the same beside the tree
    let o = MergeOpts { dry_run: true, ..local() };
    let out = spruce_vcs_core::ops::merge::merge_in(&repo, "task".into(), &o).unwrap();
    assert_eq!(out.data["main"].as_str(), Some(main.as_str()));
    assert_eq!(out.data["head"].as_str(), Some(head.as_str()));
    assert_eq!(out.data["tree"].as_str(), Some(r.tree.as_str()));
    assert_eq!(out.data["structural"], serde_json::json!([]));
}

#[test]
fn expect_main_and_tree_refuse_a_moved_main_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = world(tmp.path());
    let dry = repo.branch_merge("task", &MergeOpts { dry_run: true, ..local() }).unwrap();
    let new_main = move_main(&work, "c.txt", "c\n");
    let expect =
        MergeOpts { expect_main: Some(dry.main_before.clone()), expect_tree: Some(dry.tree.clone()), ..local() };
    let e = repo.branch_merge("task", &expect).unwrap_err();
    let MergeError::MainMoved { main, tree } = e else { panic!("{e:?}") };
    assert_eq!(main.as_deref(), Some(new_main.as_str()), "the new main is in the error");
    let tree = tree.expect("the merge on the new main");
    assert_ne!(tree, dry.tree);
    assert_eq!(git(&work, &["rev-parse", "main"]), new_main, "nothing landed");
    assert_eq!(repo.branch("task").unwrap().status, Status::Open);
    // a tree alone is checked too
    let e = repo.branch_merge("task", &MergeOpts { expect_tree: Some(dry.tree.clone()), ..local() }).unwrap_err();
    assert!(matches!(&e, MergeError::MainMoved { tree: Some(t), .. } if *t == tree), "{e:?}");
    // with what the error said, it lands on exactly that
    let o = MergeOpts { expect_main: Some(new_main.clone()), expect_tree: Some(tree.clone()), ..local() };
    let r = repo.branch_merge("task", &o).unwrap();
    let commit = r.commit.unwrap();
    assert_eq!(git(&work, &["rev-parse", &format!("{commit}^{{tree}}")]), tree);
    assert_eq!(git(&work, &["rev-parse", &format!("{commit}^")]), new_main);
    assert_eq!(r.main_before, new_main);
}

#[test]
fn a_local_landing_of_an_unpushed_branch_needs_no_network() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, remote, repo) = world(tmp.path());
    let head = git(&work, &["rev-parse", "task"]);
    let remote_main = git(&remote, &["rev-parse", "main"]);
    // a remote that cannot be reached: any fetch or push would fail
    git(&work, &["remote", "set-url", "origin", &tmp.path().join("gone.git").to_string_lossy()]);
    let o = MergeOpts {
        head: Some(head.clone()),
        auto_pull: false,
        trailers: vec![("Committed-By".into(), "CM".into())],
        ..local()
    };
    let r = repo.branch_merge("task", &o).unwrap();
    let commit = r.commit.clone().unwrap();
    assert_eq!(git(&work, &["rev-parse", "main"]), commit);
    assert_eq!(r.head, head);
    let msg = git(&work, &["log", "-1", "--format=%B", &commit]);
    assert!(msg.starts_with("Do the task\n"), "{msg}");
    assert!(msg.contains("Spruce-Branch: task\n") && msg.ends_with("Committed-By: CM"), "{msg}");
    let m = repo.branch("task").unwrap();
    assert_eq!((m.status, m.merged_as.as_deref()), (Status::Merged, Some(commit.as_str())));
    assert!(repo.local_head("task").is_none(), "the branch went in the same transaction");
    assert_eq!(git(&remote, &["rev-parse", "main"]), remote_main, "nothing was pushed");
    assert_eq!(git(&remote, &["for-each-ref", "refs/spruce/"]), "");
    // verify accepts it with the record here, which a fetch keeps (not published yet), and without it
    let report = repo.verify().unwrap();
    assert_eq!(report.violations, 0, "{:?}", report.checked);
    git(&work, &["remote", "set-url", "origin", &remote.to_string_lossy()]);
    repo.fetch().unwrap();
    assert_eq!(repo.branch("task").unwrap().merged_as.as_deref(), Some(commit.as_str()), "kept");
    assert_eq!(repo.verify().unwrap().violations, 0);
    git(&work, &["update-ref", "-d", "refs/spruce/branches/task"]);
    let report = repo.verify().unwrap();
    assert_eq!(report.violations, 0, "{:?}", report.checked);
    assert!(report.checked[0].record_pending);
    // once main is published, a landing without its record is a violation again
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["fetch", "-q", "origin"]);
    let report = repo.verify().unwrap();
    assert_eq!(report.checked[0].violations[0].kind, "no_meta");
}

#[test]
fn local_only_needs_a_local_main() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, _) = world(tmp.path());
    let o = Options { main: Some(Main::Remote("origin/main".into())), ..opts() };
    let repo = Repo::open(&work, o).unwrap();
    let e = repo.branch_merge("task", &local()).unwrap_err();
    assert_eq!(e.slug(), "remote_main", "{e:?}");
}

#[test]
fn a_given_head_lands_an_unpushed_branch_with_a_push() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, remote, repo) = world(tmp.path());
    // the record is published (as CM does after each change), the branch is not
    git(&work, &["push", "-q", "origin", "refs/spruce/branches/task:refs/spruce/branches/task"]);
    let e = repo.branch_merge("task", &MergeOpts::default()).unwrap_err();
    assert!(matches!(e, MergeError::Unpublished), "{e:?}");
    let head = git(&work, &["rev-parse", "task"]);
    let r = repo.branch_merge("task", &MergeOpts { head: Some("task".into()), ..MergeOpts::default() }).unwrap();
    assert_eq!(r.head, head);
    // the local main moved, the record went to the remote; the branch was never there
    assert_eq!(git(&work, &["rev-parse", "main"]), r.commit.clone().unwrap());
    let meta = git(&remote, &["cat-file", "-p", "refs/spruce/branches/task:branch.toml"]);
    assert!(meta.contains("status = \"merged\""), "{meta}");
    assert!(repo.local_head("task").is_none());
}

#[test]
fn auto_pull_can_be_turned_off() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = world(tmp.path());
    branch(&work, "task2", "main", "d.txt", "d\n");
    repo.branch_adopt(Adopt { name: "task2".into(), description: "More".into(), ..Adopt::default() }).unwrap();
    ready(&repo, "task2");
    let side = tmp.path().join("side");
    git(&work, &["worktree", "add", "-q", "-b", "side", &side.to_string_lossy(), "main"]);
    let before = git(&side, &["rev-parse", "HEAD"]);
    let r = repo.branch_merge("task", &MergeOpts { auto_pull: false, ..local() }).unwrap();
    assert_eq!(r.auto_pull["updated"], serde_json::json!([]));
    assert_eq!(git(&side, &["rev-parse", "HEAD"]), before, "the other worktree was left alone");
    let r = repo.branch_merge("task2", &local()).unwrap();
    assert_eq!(r.auto_pull["updated"][0]["branch"], "side", "{}", r.auto_pull);
    assert_ne!(git(&side, &["rev-parse", "HEAD"]), before);
}

#[test]
fn errors_are_typed() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = world(tmp.path());
    let bad = MergeOpts { trailers: vec![("Bad Key".into(), "x".into())], ..local() };
    let e = repo.branch_merge("task", &bad).unwrap_err();
    assert!(matches!(&e, MergeError::Other(e) if e.slug == "bad_trailer"), "{e:?}");
    branch(&work, "same", "main", "c.txt", "c\n");
    repo.branch_adopt(Adopt { name: "same".into(), description: "Same".into(), ..Adopt::default() }).unwrap();
    ready(&repo, "same");
    let main = move_main(&work, "b.txt", "other\n");
    let e = repo.branch_merge("task", &local()).unwrap_err();
    let MergeError::Conflict { paths, main: with } = e else { panic!("{e:?}") };
    assert_eq!((paths, with), (vec!["b.txt".to_string()], main));
    // the same change on main: nothing left to land
    move_main(&work, "c.txt", "c\n");
    let e = repo.branch_merge("same", &local()).unwrap_err();
    assert!(matches!(e, MergeError::Empty), "{e:?}");
    let e = repo.branch_merge("nope", &local()).unwrap_err();
    assert!(matches!(&e, MergeError::Other(e) if e.slug == "unknown_branch"), "{e:?}");
}

#[test]
fn a_stacked_branch_is_adopted_with_its_parent_and_lands_after_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = world(tmp.path());
    let parent_head = git(&work, &["rev-parse", "task"]);
    branch(&work, "child", "task", "c.txt", "c\n");
    let a =
        Adopt { name: "child".into(), description: "On top".into(), parent: Some("task".into()), ..Adopt::default() };
    let m = repo.branch_adopt(a).unwrap();
    ready(&repo, "child");
    assert_eq!(m.parent.as_deref(), Some("task"));
    assert_eq!((m.parent_head.as_deref(), m.base.as_str()), (Some(parent_head.as_str()), parent_head.as_str()));
    let e = repo.branch_merge("child", &local()).unwrap_err();
    assert!(matches!(&e, MergeError::ParentOpen { parent } if parent == "task"), "{e:?}");
    // a parent must be open
    let gone = Adopt { name: "x".into(), parent: Some("nope".into()), ..Adopt::default() };
    branch(&work, "x", "main", "x.txt", "x\n");
    assert_eq!(repo.branch_adopt(gone).unwrap_err().slug, "unknown_branch");
    repo.branch_merge("task", &local()).unwrap();
    let r = repo.branch_merge("child", &local()).unwrap();
    let commit = r.commit.unwrap();
    let files = git(&work, &["diff", "--name-only", &format!("{commit}^"), &commit]);
    assert_eq!(files, "c.txt", "only the child's own change");
    assert_eq!(repo.branch("child").unwrap().parent, None);
}

#[test]
fn a_tool_step_without_a_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, _, repo) = world(tmp.path());
    let step = Step {
        session: "run-1".into(),
        kind: "tool".into(),
        summary: "Read a.txt".into(),
        branch: Some("task".into()),
        ..Step::default()
    };
    let e = repo.journal_record(step).unwrap();
    assert_eq!((e.kind.as_str(), e.snapshot.as_ref()), ("tool", None));
    assert_eq!(repo.journal("run-1").unwrap().len(), 1);
}

// ---- the squash commit by someone else (`commit_as`)

const CM: &str = "CM <cm@example.com>";
const OWNER: &str = "Olga Owner <olga@example.com>";

fn as_owner(o: MergeOpts) -> MergeOpts {
    let who = Identity { name: "Olga Owner".into(), email: "olga@example.com".into(), signing_key: None };
    MergeOpts { commit_as: Some(who), ..o }
}

/// Author and committer of a commit, as git has them.
fn people(dir: &Path, commit: &str) -> [String; 2] {
    ["%an <%ae>", "%cn <%ce>"].map(|f| git(dir, &["log", "-1", &format!("--format={f}"), commit]))
}

/// `commit` is by `who`, the record of `task` and all that says who landed it by CM; `verify` and `log` say so too.
fn landed_by_cm(work: &Path, repo: &Repo, commit: &str, who: &str) {
    assert_eq!(people(work, commit), [who, who], "the commit on main");
    assert_eq!(people(work, "refs/spruce/branches/task"), [CM, CM], "the record");
    assert_eq!(repo.branch("task").unwrap().merged_by.as_deref(), Some(CM));
    let by = git(work, &["log", "-1", "--format=%(trailers:key=Spruce-Merged-By,valueonly)", commit]);
    assert_eq!(by, CM);
    let l = &repo.log(Some(1)).unwrap()[0];
    assert_eq!((l.commit.as_str(), l.merged_by.as_str(), l.merged_by_source.as_str()), (commit, CM, "trailer"));
    let report = repo.verify().unwrap();
    assert_eq!(report.violations, 0, "{:?}", report.checked);
    let c = &report.checked[0];
    assert_eq!((c.landing.merged_by.as_str(), c.role.as_deref()), (CM, Some("external_agent")));
    assert_eq!(c.on_behalf_of.as_deref(), Some("Pat <pat@example.com>"));
}

/// [`world`] whose people file knows CM and its sponsor, and not the owner of the clone; the record is published.
fn world_with_people(tmp: &Path) -> (PathBuf, PathBuf, Repo) {
    let (work, remote, repo) = world(tmp);
    std::fs::create_dir_all(work.join(".spruce")).unwrap();
    let people = "[[people]]\nname = \"Pat\"\nemail = \"pat@example.com\"\n\n[[people]]\nname = \"CM\"\n\
                  email = \"cm@example.com\"\nrole = \"external_agent\"\non_behalf_of = \"pat@example.com\"\n";
    move_main(&work, ".spruce/people.toml", people);
    git(&work, &["push", "-q", "origin", "main", "refs/spruce/branches/task"]);
    git(&work, &["fetch", "-q", "origin"]);
    (work, remote, repo)
}

/// The message of a landing without what differs from one repository to the next.
fn message(work: &Path, commit: &str) -> String {
    let all = git(work, &["log", "-1", "--format=%B", commit]);
    all.lines().filter(|l| !l.starts_with("Spruce-Head:")).collect::<Vec<_>>().join("\n")
}

#[test]
fn commit_as_changes_the_commit_on_main_and_nothing_else() {
    let push = || MergeOpts { head: Some("task".into()), ..MergeOpts::default() };
    for o in [local(), push()] {
        let mut messages = vec![];
        for (o, who) in [(o.clone(), CM), (as_owner(o.clone()), OWNER)] {
            let tmp = tempfile::tempdir().unwrap();
            let (work, remote, repo) = world_with_people(tmp.path());
            let config = git(&work, &["config", "--local", "-l"]);
            let commit = repo.branch_merge("task", &o).unwrap().commit.unwrap();
            landed_by_cm(&work, &repo, &commit, who);
            if !o.local_only {
                assert_eq!(people(&remote, "refs/spruce/branches/task"), [CM, CM], "the published record");
            }
            assert_eq!(git(&work, &["config", "--local", "-l"]), config);
            messages.push(message(&work, &commit));
        }
        assert_eq!(messages[0], messages[1], "no trailer differs");
    }
}

#[test]
#[cfg(unix)]
fn commit_as_holds_when_main_moves_during_the_push() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let (work, remote, _) = world_with_people(tmp.path());
    let repo = Repo::open(&work, Options { main: Some(Main::Remote("origin/main".into())), ..opts() }).unwrap();
    // someone else's commit reaches the remote's main during the first push
    let other = branch(&work, "other", "main", "c.txt", "c\n");
    git(&work, &["push", "-q", "origin", "other"]);
    let (hook, mark) = (work.join(".git/hooks/pre-push"), tmp.path().join("raced"));
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let script = format!(
        "#!/bin/sh\n[ -e '{mark}' ] && exit 0\ntouch '{mark}'\n\
         env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE git --git-dir='{}' update-ref refs/heads/main {other}\n",
        remote.display(),
        mark = mark.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r =
        repo.branch_merge("task", &as_owner(MergeOpts { head: Some("task".into()), ..MergeOpts::default() })).unwrap();
    assert!(mark.exists(), "the first attempt got as far as its push");
    assert_eq!(r.main_before, other, "landed by a later attempt");
    let commit = r.commit.unwrap();
    assert_eq!(git(&remote, &["rev-parse", "main"]), commit);
    assert_eq!(people(&remote, &commit), [OWNER, OWNER]);
    assert_eq!(people(&remote, "refs/spruce/branches/task"), [CM, CM]);
    assert_eq!(repo.log(Some(1)).unwrap()[0].merged_by, CM);
}

#[test]
fn commit_as_refuses_what_is_no_identity_before_anything_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, repo) = world(tmp.path());
    let state = || git(&work, &["for-each-ref"]) + &git(&work, &["count-objects", "-v"]);
    let before = state();
    let ok = "olga@example.com";
    for (name, email) in [("", ok), (" ", ok), ("<>", ok), ("a\0b", ok), ("Olga", ""), ("Olga", "<>"), ("Olga", "a\0b")]
    {
        for dry_run in [false, true] {
            let who = Identity { name: name.into(), email: email.into(), signing_key: None };
            let e = repo.branch_merge("task", &MergeOpts { commit_as: Some(who), dry_run, ..local() }).unwrap_err();
            assert_eq!(e.slug(), "bad_identity", "{name:?} {email:?}: {e:?}");
            assert_eq!(state(), before, "{name:?} {email:?}");
        }
    }
    repo.branch_merge("task", &as_owner(local())).unwrap();
}

#[test]
fn safe_mode_looks_at_commit_as_too() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, _, _) = world(tmp.path());
    let repo = Repo::open(&work, opts().safe()).unwrap();
    let main = git(&work, &["rev-parse", "main"]);
    let token = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    let who = Identity { name: token.clone(), email: "olga@example.com".into(), signing_key: None };
    let e = repo.branch_merge("task", &MergeOpts { commit_as: Some(who), ..local() }).unwrap_err();
    assert_eq!(e.slug(), "safe_blocked", "{e:?}");
    assert!(!format!("{e:?}").contains(&token));
    assert_eq!(git(&work, &["rev-parse", "main"]), main);
    let commit = repo.branch_merge("task", &as_owner(local())).unwrap().commit.unwrap();
    assert_eq!(people(&work, &commit), [OWNER, OWNER]);
}
