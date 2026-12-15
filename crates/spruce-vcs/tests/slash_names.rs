//! Branch names with `/` (`feat/a`, `cm/<ticket>`): the whole task cycle, adoption from the library, the viewer,
//! and the one thing git does not allow (`cm` next to `cm/x`).

mod common;
use common::*;
use spruce_vcs_core::{Adopt, Identity, Options, Repo};

fn setup(env: &Env) -> PathBuf {
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    a
}

fn branch<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).unwrap_or_else(|| panic!("{list:#}"))
}

fn remote_refs(env: &Env) -> String {
    env.git(&env.root, &["--git-dir", "remote.git", "for-each-ref", "--format=%(refname)"])
}

#[test]
fn task_cycle_with_slash_names() {
    let env = Env::new();
    let a = setup(&env);

    // start, commit, push, finish, merge
    let v = env.ok(&a, &["start", "--name", "feat/a", "Feature A"]);
    assert_eq!(v["branch"], "feat/a");
    assert_eq!(env.git(&a, &["symbolic-ref", "--short", "HEAD"]), "feat/a");
    std::fs::write(a.join("a.txt"), "feature a\n").unwrap();
    env.ok(&a, &["commit"]);
    env.ok(&a, &["push"]);
    let refs = remote_refs(&env);
    assert!(refs.contains("refs/heads/feat/a") && refs.contains("refs/spruce/branches/feat/a"), "{refs}");
    assert_eq!(env.ok(&a, &["status"])["branch"], "feat/a");
    let v = env.ok(&a, &["finish", "--desc", "Feature A"]);
    assert_eq!(v["branch"], "feat/a");
    let list = env.ok(&a, &["branch", "list"]);
    assert_eq!(branch(&list, "feat/a")["ready"], true);
    let (_, human) = {
        let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["branch", "list"]).output().unwrap();
        (out.status, String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert!(human.contains("* feat/a"), "{human}");
    env.ok(&a, &["merge", "feat/a"]);
    let list = env.ok(&a, &["branch", "list", "--all"]);
    assert_eq!(branch(&list, "feat/a")["status"], "merged");
    assert!(!remote_refs(&env).contains("refs/heads/feat/a"));
    let why = env.ok(&a, &["why", "a.txt:1"]);
    assert_eq!(why["branch"], "feat/a", "{why:#}");
    env.ok(&a, &["verify"]);

    // close and reopen, switch back to it
    env.ok(&a, &["start", "--name", "feat/b", "Feature B"]);
    std::fs::write(a.join("b.txt"), "feature b\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["close", "feat/b", "--reason", "later"]);
    assert_eq!(branch(&env.ok(&a, &["branch", "list", "--all"]), "feat/b")["status"], "closed");
    env.ok(&a, &["branch", "reopen", "feat/b"]);
    assert_eq!(branch(&env.ok(&a, &["branch", "list"]), "feat/b")["status"], "open");
    env.ok(&a, &["switch", "feat/b"]);
    assert_eq!(env.git(&a, &["symbolic-ref", "--short", "HEAD"]), "feat/b");
    let ops = env.ok(&a, &["op", "log"]);
    assert!(ops.to_string().contains("refs/spruce/branches/feat/b"), "{ops:#}");

    // stacked on it, split off, reverted: every new name may hold `/`
    std::fs::write(a.join("b2.txt"), "more b\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    let v = env.ok(&a, &["split", "feat/b", "--paths", "b2.txt", "--name", "feat/b-part", "Part of B"]);
    assert_eq!(v["new"], "feat/b-part", "{v:#}");
    let v = env.ok(&a, &["start", "--name", "stack/on-b", "--on", "feat/b", "On B"]);
    assert_eq!(v["parent"], "feat/b");
    let v = env.ok(&a, &["revert", "feat/a", "--name", "revert/feat-a"]);
    assert_eq!(v["branch"], "revert/feat-a");
    env.ok(&a, &["close", "stack/on-b", "revert/feat-a", "feat/b-part"]);
    env.ok(&a, &["switch", "feat/b"]);

    // a worktree: `/` becomes `~` in its directory name, which no branch name can contain
    let v = env.ok(&a, &["worktree", "add", "--name", "feat/c", "Feature C"]);
    let d = PathBuf::from(v["dir"].as_str().unwrap());
    assert_eq!(d, env.root.join("app-feat~c"));
    let v = env.ok(&a, &["worktree", "add", "--name", "feat-c", "Feature C again"]);
    assert_eq!(PathBuf::from(v["dir"].as_str().unwrap()), env.root.join("app-feat-c"));
    let wts = env.ok(&a, &["worktree"]);
    assert!(wts["worktrees"].as_array().unwrap().iter().any(|w| w["branch"] == "feat/c"), "{wts:#}");
    std::fs::write(d.join("c.txt"), "c\n").unwrap();
    env.ok(&d, &["commit", "--push"]);
    env.ok(&a, &["worktree", "remove", "feat/c"]);
    assert!(!d.exists());

    // another program's branch, adopted through the library
    env.git(&a, &["switch", "-q", "--detach", "origin/main"]);
    env.git(&a, &["switch", "-q", "-c", "cm/t1"]);
    std::fs::write(a.join("t1.txt"), "ticket one\n").unwrap();
    env.git(&a, &["add", "t1.txt"]);
    env.git(&a, &["commit", "-q", "-m", "wip"]);
    env.git(&a, &["switch", "-q", "--detach"]);
    let opts = Options {
        identity: Some(Identity { name: "CM".into(), email: "cm@example.com".into(), signing_key: None }),
        git_env: vec![
            ("GIT_CONFIG_GLOBAL".into(), env.gitconfig.to_string_lossy().into_owned()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ],
        ..Options::default()
    };
    let repo = Repo::open(&a, opts).unwrap();
    let m = repo
        .branch_adopt(Adopt {
            name: "cm/t1".into(),
            description: "Ticket one".into(),
            external_id: Some("T1".into()),
            push: true,
            ..Adopt::default()
        })
        .unwrap();
    assert_eq!(m.name, "cm/t1");
    let list = env.ok(&a, &["branch", "list"]);
    assert_eq!(branch(&list, "cm/t1")["external_id"], "T1");
    assert!(remote_refs(&env).contains("refs/spruce/branches/cm/t1"));

    // the viewer: links encode the `/`, a typed path with a bare `/` works too
    let viewer = env.viewer(&a, false);
    let (code, page) = viewer.get("/branches");
    assert_eq!(code, 200);
    assert!(page.contains("href=\"/branch/cm%2Ft1\"") && page.contains("href=\"/branch/feat%2Fb\""), "{page}");
    for path in ["/branch/cm%2Ft1", "/branch/cm/t1"] {
        let (code, page) = viewer.get(path);
        assert_eq!(code, 200, "{path}");
        assert!(page.contains("Ticket one"), "{path}: {page}");
    }
    let (code, page) = viewer.get("/branch/feat%2Fa");
    assert!(code == 200 && page.contains("Feature A"), "{page}");
    assert_eq!(viewer.get("/branch/cm/nope").0, 404);
    let (_, page) = viewer.get("/branch/feat%2Fb");
    assert!(page.contains("action=\"/branch/feat%2Fb/close\""), "{page}");
    let (code, location) = viewer.post("/branch/feat%2Fb/close", &page, &[("reason", "from the web")]);
    assert_eq!(code, 303);
    assert!(location.starts_with("/branch/feat%2Fb?flash="), "{location}");
    assert_eq!(branch(&env.ok(&a, &["branch", "list", "--all"]), "feat/b")["status"], "closed");
}

#[test]
fn a_branch_and_a_folder_of_branches_clash() {
    let env = Env::new();
    let a = setup(&env);
    env.ok(&a, &["start", "--name", "cm/t1", "Ticket one"]);
    env.ok(&a, &["switch", "--detach"]);

    for (name, other) in [("cm", "cm/t1"), ("cm/t1/x", "cm/t1"), ("main/x", "main")] {
        let (code, v) = env.spruce(&a, &["start", "--name", name, "clash"]);
        assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("name_clash")), "{name}: {v:#}");
        assert_eq!(v["clashes_with"], other, "{v:#}");
        let msg = v["error"]["message"].as_str().unwrap();
        assert!(msg.contains(&format!("'{name}'")) && msg.contains(&format!("'{other}'")), "{msg}");
    }
    // a closed branch still holds its name: its metadata ref stays
    env.ok(&a, &["close", "cm/t1"]);
    let (code, v) = env.spruce(&a, &["start", "--name", "cm", "clash"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("name_clash")), "{v:#}");
    // a name made from the summary gets a suffix instead
    let v = env.ok(&a, &["start", "cm"]);
    let name = v["branch"].as_str().unwrap();
    assert!(name.starts_with("cm-"), "{name}");
    // names git or spruce cannot take
    for bad in ["origin/x", "refs/heads/x", "a//b", "a/", "/a", "a/.b", "a.lock/b"] {
        let (code, v) = env.spruce(&a, &["start", "--name", bad, "bad"]);
        assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_name")), "{bad}: {v:#}");
    }
    // adopt refuses too: a plain git branch `cm` (possible locally once `cm/t1` is closed) cannot get metadata
    env.git(&a, &["branch", "cm"]);
    let (code, v) = env.spruce(&a, &["branch", "adopt", "cm"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("name_clash")), "{v:#}");
}
