//! The library API used directly: no CLI, no process-wide state.

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::error::{CONFLICT, DIRTY, ErrorKind, GENERAL, INTEGRITY, LOCKED, NETWORK, UNCERTIFIED, USAGE};
use spruce_vcs_core::ops::{branch, setup, work};
use spruce_vcs_core::{Identity, Options, Repo};
use std::path::Path;

/// Git config of the machine is not read: tests see only what they set.
fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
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
    ];
    for code in [GENERAL, USAGE, LOCKED, DIRTY, CONFLICT, NETWORK, UNCERTIFIED, INTEGRITY] {
        assert!(kinds.iter().any(|k| k.code() == code), "exit code {code} has no error kind");
    }
    for k in &kinds {
        assert!((1..=8).contains(&k.code()), "{k:?}");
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
