//! The library API used directly: no CLI, no process-wide state.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::error::{
    CONFLICT, DIRTY, ErrorKind, GENERAL, INTEGRITY, LOCKED, MERGE_POLICY, NETWORK, UNCERTIFIED, USAGE,
};
use spruce_vcs_core::ops::{branch, setup, work};
use spruce_vcs_core::{Identity, Options, Repo};
use std::path::Path;

/// Git config of the machine is not read: tests see only what they set.
fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("PATH".into(), github::path_with_gh()),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ("GIT_AUTHOR_DATE".into(), "2026-12-14T12:00:00Z".into()),
        ("GIT_COMMITTER_DATE".into(), "2026-12-14T12:00:00Z".into()),
    ]
}

fn opts(name: &str) -> Options {
    Options {
        identity: Some(Identity {
            name: name.into(),
            email: format!("{}@example.com", name.to_lowercase()),
            signing_key: None,
        }),
        git_env: isolated(),
        ..Options::default()
    }
}

fn seeded(tmp: &Path) -> String {
    let bare = tmp.join("remote.git");
    setup::init(tmp.join("seed"), None, Some(bare.clone()), DEFAULT_CONFIG, opts("Seeder")).unwrap();
    bare.to_string_lossy().into_owned()
}

#[test]
fn repo_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Repo>();
}

#[test]
fn two_identities_in_two_threads() {
    let tmp = tempfile::tempdir().unwrap();
    let url = seeded(tmp.path());
    let people = ["Alice", "Bob"];
    let handles: Vec<_> = people
        .iter()
        .map(|who| {
            let (who, url, dir) = (who.to_string(), url.clone(), tmp.path().join(who.to_lowercase()));
            std::thread::spawn(move || {
                let o = opts(&who);
                setup::clone(url, dir.clone(), o.clone()).unwrap();
                github::make_private(&dir);
                let repo = Repo::open(&dir, o).unwrap();
                let name = format!("task-{}", who.to_lowercase());
                branch::start(&repo, vec![format!("work of {who}")], Some(name.clone()), false, None).unwrap();
                std::fs::write(dir.join(format!("{who}.txt")), &who).unwrap();
                work::commit(&repo, vec![], true, false).unwrap();
                branch::desc(&repo, vec![format!("{who} adds a file")], None, false).unwrap();
                let m = repo.branch_ready(&name, None, None).unwrap();
                assert_eq!(m.ready_head, repo.remote_head(&name));
                let head = m.ready_head.unwrap();
                let author = repo.git.run(&["log", "-1", "--format=%an <%ae> / %cn", &head]).unwrap();
                (who, name, author)
            })
        })
        .collect();
    for h in handles {
        let (who, name, author) = h.join().unwrap();
        let lower = who.to_lowercase();
        assert_eq!(author, format!("{who} <{lower}@example.com> / {who}"), "{name}");
    }
    // both branches are visible to a third party, with their own authors in the metadata
    let viewer = Repo::open(&tmp.path().join("seed"), opts("Viewer")).unwrap();
    viewer.fetch().unwrap();
    let list = viewer.branch_list().unwrap();
    for who in people {
        let m = list.iter().find(|m| m.name == format!("task-{}", who.to_lowercase())).expect("branch listed");
        assert_eq!(m.author, who);
        assert!(m.ready_head.is_some());
    }
    let missing = viewer.branch("nope").unwrap_err();
    assert_eq!(missing.kind, ErrorKind::NotFound("branch".into()));
    assert_eq!(missing.code(), USAGE);
}

#[test]
fn library_default_pushes_no_journal() {
    let o = Options::default();
    assert_eq!(o.journal_push, Some(spruce_vcs_core::JournalPush::None));
    let tmp = tempfile::tempdir().unwrap();
    seeded(tmp.path());
    let repo = Repo::open(&tmp.path().join("seed"), o).unwrap();
    assert_eq!(repo.config.journal.push, "none", "the repository says `all`, the library default wins");
    let cli = Repo::open(&tmp.path().join("seed"), Options::from_config()).unwrap();
    assert_eq!(cli.config.journal.push, "all");
}

#[test]
fn every_exit_code_has_a_kind() {
    let kinds = [
        ErrorKind::General,
        ErrorKind::Git { status: 128, stderr: String::new() },
        ErrorKind::Usage,
        ErrorKind::NotFound("branch".into()),
        ErrorKind::Locked,
        ErrorKind::Dirty,
        ErrorKind::Conflict { paths: vec!["a".into()] },
        ErrorKind::RefMoved { name: "refs/heads/x".into(), expected: "1".into(), actual: "2".into() },
        ErrorKind::Network,
        ErrorKind::Auth,
        ErrorKind::Uncertified,
        ErrorKind::Integrity,
        ErrorKind::MergePolicy { blockers: vec![] },
    ];
    for code in [GENERAL, USAGE, LOCKED, DIRTY, CONFLICT, NETWORK, UNCERTIFIED, INTEGRITY, MERGE_POLICY] {
        assert!(kinds.iter().any(|k| k.code() == code), "exit code {code} has no error kind");
    }
    for k in &kinds {
        assert!((1..=9).contains(&k.code()), "{k:?}");
    }
}

#[test]
fn local_main_without_remote_compare_and_swap() {
    let tmp = tempfile::tempdir().unwrap();
    let o = Options { main: Some(spruce_vcs_core::Main::Local("main".into())), ..opts("Solo") };
    setup::init(tmp.path().join("solo"), None, None, DEFAULT_CONFIG, o.clone()).unwrap();
    let repo = Repo::open(&tmp.path().join("solo"), o).unwrap();
    assert!(repo.is_local_main());
    assert_eq!(repo.main_ref(), "refs/heads/main");
    let main = repo.main_head().expect("seeded");
    repo.fetch().unwrap(); // nothing to fetch, not an error
    let up = |expect: Option<String>| spruce_vcs_core::repo::RefUpdate {
        src: Some(main.clone()),
        dst: "refs/spruce/test".into(),
        expect,
    };
    repo.push(&[up(None)]).unwrap();
    let moved = repo.push(&[up(None)]).unwrap_err();
    match &moved.kind {
        ErrorKind::RefMoved { name, actual, .. } => {
            assert_eq!(name, "refs/spruce/test");
            assert_eq!(actual, &main);
        }
        k => panic!("{k:?}"),
    }
    assert_eq!(moved.code(), CONFLICT);
    repo.push(&[up(Some(main.clone()))]).unwrap();
    branch::start(&repo, vec!["solo work".into()], Some("solo-work".into()), false, None).unwrap();
    assert_eq!(repo.remote_head("solo-work"), repo.head(), "without a remote the local branch is the published one");
}

#[test]
fn trailers_name_branch_head_and_lander() {
    let m = spruce_vcs_core::BranchMeta {
        format: 1,
        name: "t".into(),
        author: "Ann".into(),
        created: String::new(),
        base: "b".into(),
        status: spruce_vcs_core::meta::Status::Open,
        head: "h1".into(),
        ready_head: None,
        merged_as: None,
        closed_reason: None,
        merged_by: None,
        external_id: Some("X-1".into()),
        description: String::new(),
        ..Default::default()
    };
    assert_eq!(spruce_vcs_core::trailers(&m), "Spruce-Branch: t\nSpruce-Head: h1\nSpruce-Author: Ann\n");
    let landed = spruce_vcs_core::BranchMeta { ready_head: Some("h2".into()), merged_by: Some("Q <q@x>".into()), ..m };
    assert_eq!(
        spruce_vcs_core::trailers(&landed),
        "Spruce-Branch: t\nSpruce-Head: h2\nSpruce-Author: Ann\nSpruce-Merged-By: Q <q@x>\n"
    );
}

/// Plain git in `dir`, with no config of the machine.
fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The way CM works: main is a local branch, a bare remote holds the branches and their metadata. Branch `task`
/// (one commit) is adopted and pushed. Returns the clone, the remote and the options.
fn train_world(tmp: &Path) -> (std::path::PathBuf, std::path::PathBuf, Options) {
    let (remote, work) = (tmp.join("remote.git"), tmp.join("work"));
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    git_in(&remote, &["init", "-q", "--bare", "-b", "main"]);
    git_in(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git_in(&work, &["add", "-A"]);
    git_in(&work, &["commit", "-q", "-m", "start"]);
    git_in(&work, &["remote", "add", "origin", &remote.to_string_lossy()]);
    github::make_private(&work);
    git_in(&work, &["push", "-q", "origin", "main"]);
    git_in(&work, &["switch", "-q", "-c", "task"]);
    std::fs::write(work.join("b.txt"), "b\n").unwrap();
    git_in(&work, &["add", "-A"]);
    git_in(&work, &["commit", "-q", "-m", "task work"]);
    git_in(&work, &["switch", "-q", "--detach", "main"]);
    let o = Options { main: Some(spruce_vcs_core::Main::Local("main".into())), ..opts("Train") };
    let repo = Repo::open(&work, o.clone()).unwrap();
    let a =
        spruce_vcs_core::Adopt { name: "task".into(), description: "Do it".into(), push: true, ..Default::default() };
    repo.branch_adopt(a).unwrap();
    (work, remote, o)
}

#[test]
fn branch_merged_wants_a_commit_on_main() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, remote, o) = train_world(tmp.path());
    let repo = Repo::open(&work, o).unwrap();
    let head = git_in(&work, &["rev-parse", "task"]);
    let before = git_in(&remote, &["rev-parse", "refs/spruce/branches/task"]);
    let e = repo.branch_merged("task", &head, None).unwrap_err();
    assert_eq!(e.slug, "not_on_main", "{e:?}");
    assert_eq!(e.code(), USAGE);
    let e = repo.branch_merged("task", "no-such-commit", None).unwrap_err();
    assert_eq!(e.slug, "unknown_commit", "{e:?}");
    assert_eq!(git_in(&remote, &["rev-parse", "refs/spruce/branches/task"]), before, "nothing was written");
    assert_eq!(repo.branch("task").unwrap().status, spruce_vcs_core::meta::Status::Open);
}

/// Another clone moves `task`'s metadata on the remote while the call runs: after its fetch (from this clone's
/// `reference-transaction` hook, which git runs while the fetch updates the refs it brought), before its push. The
/// push loses the compare-and-swap (`remote_moved`), the call fetches again and builds on the other clone's commit.
fn race_once(work: &Path, other: &Path) {
    let other_s = other.to_string_lossy();
    let mark = work.join(".git/raced");
    let script = format!(
        "#!/bin/sh\n\
         [ \"$1\" = committed ] || exit 0\n\
         [ -e '{mark}' ] && exit 0\n\
         grep -q refs/remotes/origin/task || exit 0\n\
         touch '{mark}'\n\
         unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_TRACE2_EVENT\n\
         cd '{other_s}' || exit 1\n\
         git fetch -q origin '+refs/spruce/branches/*:refs/spruce/branches/*' || exit 1\n\
         c=$(git commit-tree refs/spruce/branches/task^{{tree}} -p refs/spruce/branches/task -m 'desc by another clone') || exit 1\n\
         git push -q origin \"$c:refs/spruce/branches/task\" >&2 || exit 1\n\
         echo \"$c\" > '{mark}'\n",
        mark = mark.display(),
    );
    // the call's fetch brings a new head of `task` (its objects are here already, its ref is not): the hook runs then
    git_in(other, &["fetch", "-q", "origin"]);
    git_in(other, &["switch", "-q", "--detach", "origin/task"]);
    std::fs::write(other.join("c.txt"), format!("{}\n", git_in(other, &["rev-parse", "HEAD"]))).unwrap();
    git_in(other, &["add", "-A"]);
    git_in(other, &["commit", "-q", "-m", "more work"]);
    git_in(other, &["push", "-q", "origin", "HEAD:refs/heads/task"]);
    git_in(work, &["fetch", "-q", "--refmap=", "origin", "refs/heads/task"]);
    let hook = work.join(".git/hooks/reference-transaction");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = std::fs::remove_file(&mark);
}

/// The commit the other clone pushed during the call (the hook writes it to its mark file).
fn raced_commit(work: &Path) -> String {
    let c = std::fs::read_to_string(work.join(".git/raced")).unwrap_or_default().trim().to_string();
    assert_eq!(c.len(), 40, "the other clone moved the metadata during the call: {c:?}");
    c
}

#[test]
fn branch_ready_and_merged_retry_when_the_metadata_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let (work, remote, o) = train_world(tmp.path());
    let other = tmp.path().join("other");
    git_in(tmp.path(), &["clone", "-q", &remote.to_string_lossy(), &other.to_string_lossy()]);
    let repo = Repo::open(&work, o).unwrap();

    race_once(&work, &other);
    let head = git_in(&other, &["rev-parse", "HEAD"]);
    let m = repo.branch_ready("task", Some(&head), None).unwrap();
    assert_eq!(m.ready_head.as_deref(), Some(head.as_str()));
    let theirs = raced_commit(&work);
    let ours = git_in(&remote, &["rev-parse", "refs/spruce/branches/task"]);
    assert_eq!(git_in(&remote, &["rev-parse", &format!("{ours}^1")]), theirs, "ready was built on the other clone's");
    let meta = git_in(&remote, &["cat-file", "-p", &format!("{ours}:branch.toml")]);
    assert!(meta.contains(&format!("ready_head = \"{head}\"")), "{meta}");

    // land it on the local main, then report it while the metadata moves again
    let main = git_in(&work, &["rev-parse", "main"]);
    let tree = git_in(&work, &["rev-parse", &format!("{head}^{{tree}}")]);
    let landing = git_in(&work, &["commit-tree", &tree, "-p", &main, "-p", &head, "-m", "Do it"]);
    git_in(&work, &["update-ref", "refs/heads/main", &landing, &main]);
    race_once(&work, &other);
    let m = repo.branch_merged("task", &landing, None).unwrap();
    assert_eq!(m.merged_as.as_deref(), Some(landing.as_str()));
    let theirs = raced_commit(&work);
    let ours = git_in(&remote, &["rev-parse", "refs/spruce/branches/task"]);
    assert_eq!(git_in(&remote, &["rev-parse", &format!("{ours}^1")]), theirs, "merged was built on the other clone's");
    let meta = git_in(&remote, &["cat-file", "-p", &format!("{ours}:branch.toml")]);
    assert!(meta.contains("status = \"merged\"") && meta.contains(&format!("ready_head = \"{head}\"")), "{meta}");
}

fn plain_git(dir: &std::path::Path, args: &[&str]) -> String {
    let id = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(id)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A program with default options follows `records = "local"` of the clone.
#[test]
fn default_options_follow_local_records() {
    let tmp = tempfile::tempdir().unwrap();
    let git = plain_git;
    let (bare, work) = (tmp.path().join("r.git"), tmp.path().join("work"));
    git(tmp.path(), &["init", "-q", "--bare", "-b", "main", "r.git"]);
    git(tmp.path(), &["init", "-q", "-b", "main", "work"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["branch", "task"]);
    std::fs::create_dir_all(work.join(".git/spruce")).unwrap();
    std::fs::write(work.join(".git/spruce/config.toml"), "records = \"local\"\n").unwrap();
    let identity = spruce_vcs_core::Identity { name: "T".into(), email: "t@example.com".into(), signing_key: None };
    let opts = spruce_vcs_core::Options { identity: Some(identity), ..Default::default() };
    let repo = spruce_vcs_core::Repo::open(&work, opts).unwrap();
    assert!(repo.local_records());
    let adopt = spruce_vcs_core::Adopt { name: "task".into(), push: true, ..Default::default() };
    repo.branch_adopt(adopt).unwrap();
    repo.branch_ready("task", None, Some("A task".into())).unwrap();
    repo.fetch().unwrap();
    assert_eq!(repo.branch_list().unwrap().len(), 1);
    assert_eq!(git(&bare, &["for-each-ref", "--format=%(refname)"]), "refs/heads/main\nrefs/heads/task");
}

/// `branch_ready` and `branch_merged` fetch one branch's record only: an emptied remote is noticed there too, and one
/// record that went is not taken for that.
#[test]
fn a_fetch_of_one_branch_keeps_records_of_an_emptied_remote() {
    for emptied in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let git = plain_git;
        let (bare, work) = (tmp.path().join("r.git"), tmp.path().join("work"));
        git(tmp.path(), &["init", "-q", "--bare", "-b", "main", "r.git"]);
        git(tmp.path(), &["init", "-q", "-b", "main", "work"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        github::make_private(&work);
        git(&work, &["push", "-q", "origin", "main"]);
        let identity = spruce_vcs_core::Identity { name: "T".into(), email: "t@example.com".into(), signing_key: None };
        let git_env = vec![("PATH".into(), github::path_with_gh())];
        let opts = spruce_vcs_core::Options { identity: Some(identity), git_env, ..Default::default() };
        let repo = spruce_vcs_core::Repo::open(&work, opts).unwrap();
        for name in ["a", "b", "c"] {
            git(&work, &["branch", name]);
            let adopt = spruce_vcs_core::Adopt { name: name.into(), push: true, ..Default::default() };
            repo.branch_adopt(adopt).unwrap();
        }
        let gone: &[&str] = if emptied { &["a", "b", "c"] } else { &["a"] };
        for name in gone {
            git(&bare, &["update-ref", "-d", &format!("refs/spruce/branches/{name}")]);
        }
        let ready = repo.branch_ready("a", None, Some("Task a".into()));
        assert_eq!(ready.is_ok(), emptied, "{ready:?}");
        assert_eq!(repo.local_records(), emptied);
        assert_eq!(repo.branch_list().unwrap().len(), if emptied { 3 } else { 2 });
        assert_eq!(repo.take_journal_warnings().len(), usize::from(emptied));
        let there = git(&bare, &["for-each-ref", "--format=%(refname)", "refs/spruce"]);
        assert_eq!(there.lines().count(), if emptied { 0 } else { 2 });
    }
}

/// A clone with the refspecs `spruce init` writes, and the git processes started for its opens.
struct Mirrored {
    tmp: tempfile::TempDir,
    work: std::path::PathBuf,
}

const HEADS: &str = "+refs/heads/*:refs/remotes/origin/*";

impl Mirrored {
    fn new() -> Mirrored {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        plain_git(tmp.path(), &["init", "-q", "--bare", "-b", "main", "r.git"]);
        plain_git(tmp.path(), &["init", "-q", "-b", "main", "work"]);
        plain_git(&work, &["commit", "-q", "--allow-empty", "-m", "first"]);
        plain_git(&work, &["remote", "add", "origin", tmp.path().join("r.git").to_str().unwrap()]);
        for p in ["refs/spruce/branches/*", "refs/spruce/marks/*", "refs/marks/*"] {
            plain_git(&work, &["config", "--add", "remote.origin.fetch", &format!("+{p}:{p}")]);
        }
        std::fs::create_dir_all(work.join(".git/spruce")).unwrap();
        Mirrored { tmp, work }
    }

    fn records(&self, value: &str) {
        std::fs::write(self.work.join(".git/spruce/config.toml"), format!("records = \"{value}\"\n")).unwrap();
    }

    /// Open it; how many git processes that started.
    fn open(&self, local_records: bool) -> usize {
        let trace = tempfile::tempdir_in(self.tmp.path()).unwrap(); // a directory: one file per git process
        let git_env = [
            ("GIT_TRACE2_EVENT", trace.path().to_str().unwrap()),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ];
        let git_env = git_env.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
        let opts = spruce_vcs_core::Options { git_env, local_records, ..Default::default() };
        spruce_vcs_core::Repo::open(&self.work, opts).unwrap();
        std::fs::read_dir(trace.path()).unwrap().count()
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.work.join(".git/config")).unwrap()
    }

    fn specs(&self) -> String {
        plain_git(&self.work, &["config", "--get-all", "remote.origin.fetch"])
    }
}

/// `Repo::open` alone takes the record refspecs out of git's config; a later open starts no git process for it.
#[test]
fn opening_with_local_records_stops_mirroring() {
    let m = Mirrored::new();
    m.records("local");
    let first = m.open(false);
    let shared = m.open(false);
    assert_eq!(first, shared + 3, "one process for each refspec");
    assert_eq!(m.specs(), HEADS);
    let clean = m.config();
    assert_eq!(m.open(false), shared, "nothing left to remove");
    assert_eq!(m.config(), clean);
}

/// With shared records too, and with those only the program keeps local: a plain `git fetch --prune` would delete what
/// the remote has not got yet. Only the refspecs of records go: journals follow their own setting.
#[test]
fn opening_with_shared_records_stops_mirroring_too() {
    let others = ["+refs/spruce/journal/*:refs/spruce/remotes/origin/journal/*", "+refs/notes/*:refs/notes/*"];
    for (local_records, setting) in [(false, None), (true, None), (false, Some("remote")), (true, Some("remote"))] {
        let m = Mirrored::new();
        setting.iter().for_each(|s| m.records(s));
        for o in others {
            plain_git(&m.work, &["config", "--add", "remote.origin.fetch", o]);
        }
        let first = m.open(local_records);
        assert_eq!(m.specs().lines().collect::<Vec<_>>(), [HEADS, others[0], others[1]], "{local_records} {setting:?}");
        let clean = m.config();
        assert_eq!(first, m.open(local_records) + 3, "nothing left to remove");
        assert_eq!(m.config(), clean);
    }
}

/// A git config that cannot be written now: the open succeeds and the next one tries again.
#[test]
fn opening_works_when_the_git_config_cannot_be_written() {
    let m = Mirrored::new();
    m.records("local");
    let (before, lock) = (m.config(), m.work.join(".git/config.lock"));
    std::fs::write(&lock, "").unwrap(); // a parallel `git config`
    m.open(false);
    assert_eq!(m.config(), before);
    assert!(lock.exists(), "the lock is the other command's");
    std::fs::remove_file(&lock).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |m: u32| std::fs::Permissions::from_mode(m);
        std::fs::set_permissions(m.work.join(".git"), mode(0o555)).unwrap();
        m.open(false); // (root writes all the same)
        std::fs::set_permissions(m.work.join(".git"), mode(0o755)).unwrap();
    }
    m.open(false);
    assert_eq!(m.specs(), HEADS);
}

#[test]
fn records_left_names_what_the_remote_lacks() {
    use spruce_vcs_core::meta::{self, meta_ref};
    use spruce_vcs_core::{Adopt, repo::RefUpdate};
    let tmp = tempfile::tempdir().unwrap();
    let (work, origin, o) = train_world(tmp.path());
    let r = Repo::open(&work, o.clone()).unwrap();
    r.fetch().unwrap();
    let there = |n: &str| plain_git(&origin, &["for-each-ref", "--format=%(objectname)", &meta_ref(n)]);
    plain_git(&work, &["branch", "kept", "origin/main"]);
    r.branch_adopt(Adopt { name: "kept".into(), description: "Kept".into(), ..Adopt::default() }).unwrap();
    let left = r.records_left().unwrap();
    assert_eq!((left.pending.len(), left.conflicts.len(), left.held), (0, 0, vec![meta_ref("kept")]));
    // accepted, then sent by a push with nothing else in it; the held one is not
    let (m, _) = meta::read(&r.git, "kept").unwrap().unwrap();
    let c = meta::write(&r.git, &meta::BranchMeta { name: "new".into(), ..m }, &[], "start").unwrap();
    r.update_local(&[RefUpdate { src: Some(c.clone()), dst: meta_ref("new"), expect: None }]).unwrap();
    assert_eq!(r.records_left().unwrap().pending, [meta_ref("new")]);
    r.push(&[]).unwrap();
    assert_eq!((there("new"), there("kept")), (c.clone(), String::new()));
    let left = r.records_left().unwrap();
    assert_eq!((left.pending.len(), left.held), (0, vec![meta_ref("kept")]));
    // a push of its own ref publishes it
    let kept = r.git.rev(&meta_ref("kept"));
    r.push(&[RefUpdate { src: kept.clone(), dst: meta_ref("kept"), expect: kept.clone() }]).unwrap();
    assert_eq!(Some(there("kept")), kept);
    assert_eq!(r.records_left().unwrap(), Default::default());
    // both sides changed one
    let (m, _) = meta::read(&r.git, "new").unwrap().unwrap();
    let ours = meta::write(&r.git, &m, std::slice::from_ref(&c), "ours").unwrap();
    let theirs = meta::write(&r.git, &m, std::slice::from_ref(&c), "theirs").unwrap();
    plain_git(&work, &["push", "-q", "origin", &format!("{theirs}:{}", meta_ref("new"))]);
    r.update_local(&[RefUpdate { src: Some(ours.clone()), dst: meta_ref("new"), expect: Some(c) }]).unwrap();
    r.fetch().unwrap();
    let left = r.records_left().unwrap();
    assert_eq!((left.pending.len(), left.held.len(), left.conflicts.len()), (0, 0, 1));
    let both = &left.conflicts[0];
    assert_eq!((&both.name, &both.here, &both.remote), (&meta_ref("new"), &Some(ours), &Some(theirs)));
}
