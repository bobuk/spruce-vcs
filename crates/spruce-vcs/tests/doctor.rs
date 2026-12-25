//! `spruce doctor`: every outcome of its checks, what `--fix` does and leaves alone, the limits of time, and the daily
//! reminder. See `doctor/world.rs` for the machine the tests make up.

#[path = "doctor/world.rs"]
mod world;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};
use world::*;

/// (name, title, its config, its instructions, an event of its own) relative to the home or the project.
const AGENTS: [(&str, &str, &str, &str); 4] = [
    ("claude", ".claude/settings.json", ".claude/skills/spruce/SKILL.md", "Stop"),
    ("codex", ".codex/hooks.json", ".agents/skills/spruce/SKILL.md", "Stop"),
    ("gemini", ".gemini/settings.json", ".agents/skills/spruce/SKILL.md", "AfterAgent"),
    ("cursor", ".cursor/hooks.json", ".agents/skills/spruce/SKILL.md", "stop"),
];

/// The places an agent can be set up in: (scope, flag, folder).
fn places(w: &World) -> [(&'static str, &'static str, PathBuf); 2] {
    [("global", " --global", w.home.clone()), ("project", "", w.app.clone())]
}

fn install(w: &World, agent: &str, flag: &str) {
    let mut args = vec!["agent", "install", agent];
    args.extend(flag.split_whitespace());
    w.ok(&w.app, &args);
}

// ---- the machine ----

#[test]
fn outside_a_repository_the_machine_is_checked() {
    let w = World::empty().with_agents();
    let r = w.doctor_in(&w.root);
    assert_eq!(r.code, 0);
    r.is("git.version", "machine", "ok/checked/supported");
    r.is("spruce.binary", "machine", "ok/checked/running");
    r.is("spruce.path", "machine", "ok/checked/same");
    r.is("access.temp", "machine", "ok/checked/usable");
    r.is("signing", "global", "ok/checked/unconfigured");
    r.is("agent.codex.hooks", "global", "warning/checked/missing");
    for id in
        ["repository", "disk.worktree", "access.git", "attributes", "driver.lock", "remote.project", "journal.mode"]
    {
        r.is(id, "repository", "-/not_applicable/not_applicable");
    }
    // the fields that were always there, and those that need a repository
    let v = &r.json;
    assert_eq!((&v["fsmonitor_daemons"], &v["leaked"], &v["fixed"]), (&json!([]), &json!(0), &json!(false)));
    for k in ["tracked_secrets", "records", "unrecorded"] {
        assert!(v.get(k).is_none(), "{k}");
    }
    assert!(v["journal"].is_null());
    w.no_agent_was_started();
}

#[test]
fn versions_of_git() {
    let w = World::empty();
    let git = w.bin.join("git").canonicalize().unwrap();
    for (says, want) in [
        ("git version 2.38.0", "ok/checked/supported"),
        ("git version 3.0.1 (S3NT1NEL)", "ok/checked/supported"),
        ("git version 2.37.9", "blocker/checked/too_old"),
        ("git version 1.99", "blocker/checked/too_old"),
        ("S3NT1NEL", "warning/incomplete/unknown"),
    ] {
        w.fake("git", &format!("[ \"$1\" = --version ] || exec '{}' \"$@\"\necho '{says}'", git.display()));
        let r = w.doctor_in(&w.root);
        let c = r.is("git.version", "machine", want);
        assert_eq!(r.code, i32::from(want.starts_with("blocker")));
        assert!(want.starts_with("ok") || c["commands"][0].as_str().unwrap().contains("git"));
    }
    std::fs::remove_file(w.bin.join("git")).unwrap();
    let r = w.doctor_in(&w.root);
    assert!(r.is("git.version", "machine", "blocker/checked/missing")["reason"].as_str().unwrap().contains("2.38"));
    r.is("repository", "", "warning/incomplete/unknown");
}

#[test]
fn the_spruce_in_path() {
    let w = World::new();
    w.fake("spruce", "echo 'spruce 0.1.0 S3NT1NEL'; echo S3NT1NEL >&2");
    let r = w.doctor();
    let c = r.is("spruce.path", "machine", "warning/checked/other_version");
    assert!(c["reason"].as_str().unwrap().contains("spruce 0.1.0,"), "{c:#}");
    assert_eq!(c["path"], w.bin.join("spruce").to_str().unwrap());
    // the commands name this one then
    let me = std::env::var("CARGO_BIN_EXE_spruce").unwrap_or(SPRUCE.into());
    assert_eq!(r.check("spruce.binary", "")["path"], PathBuf::from(&me).canonicalize().unwrap().to_str().unwrap());

    w.fake("spruce", "echo S3NT1NEL; exit 1");
    w.doctor().is("spruce.path", "machine", "warning/incomplete/unknown");
    std::fs::remove_file(w.bin.join("spruce")).unwrap();
    let r = w.doctor();
    r.is("spruce.path", "machine", "warning/checked/missing");
    assert!(r.commands("spruce.path", "")[0].starts_with("export PATH="));
}

#[test]
fn room_on_the_volumes() {
    let mut w = World::new();
    let gib = 1u64 << 30;
    for (bytes, want) in [
        (gib, "ok/checked/enough"),
        (gib - 1, "warning/checked/low"),
        (1, "warning/checked/low"),
        (0, "blocker/checked/full"),
    ] {
        for volume in ["worktree", "git", "journal"] {
            w.set("SPRUCE_TEST_DOCTOR", format!("{PATIENT};space.{volume}={bytes}"));
            let r = w.doctor();
            let c = r.is(&format!("disk.{volume}"), "repository", want);
            assert_eq!(r.code, i32::from(bytes == 0));
            if !want.starts_with("ok") {
                let at = c["path"].as_str().unwrap();
                assert_eq!(c["commands"], json!([format!("df -h {at}")]));
            }
        }
    }
}

#[test]
fn access_to_the_folders() {
    if is_root() {
        return;
    }
    let mut w = World::new();
    let spruce = w.app.join(".git/spruce");
    std::fs::create_dir_all(&spruce).unwrap();
    for (id, dir) in [
        ("access.worktree", w.app.clone()),
        ("access.git", w.app.join(".git/refs")),
        ("access.spruce", spruce),
        ("access.journal", w.app.join(".git/objects")),
    ] {
        mode(&dir, 0o555);
        let r = w.doctor();
        mode(&dir, 0o755);
        assert_eq!(r.code, 1, "{id}");
        let c = r.is(id, "repository", "blocker/checked/not_writable");
        assert_eq!((c["path"].as_str(), &c["commands"]), (dir.to_str(), &json!([format!("ls -ld {}", dir.display())])));
        // nobody's rights are changed for them
        mode(&dir, 0o555);
        let r = w.fix();
        assert!(r.repairs().is_empty(), "{:#}", r.json["repairs"]);
        r.is(id, "repository", "blocker/checked/not_writable");
        mode(&dir, 0o755);
    }
    // what cannot be read, and a file where a folder has to be
    let spruce = w.app.join(".git/spruce");
    mode(&spruce, 0o333);
    let r = w.doctor();
    mode(&spruce, 0o755);
    let c = r.is("access.spruce", "repository", "blocker/checked/not_readable");
    assert_eq!(c["commands"], json!([format!("ls -ld {}", spruce.display())]));
    for (id, dir) in [
        ("access.worktree", w.app.clone()),
        ("access.git", w.app.join(".git/refs")),
        ("access.journal", w.app.join(".git/objects")),
    ] {
        mode(&dir, 0o333);
        let r = w.doctor();
        mode(&dir, 0o755);
        assert_eq!(r.is(id, "repository", "blocker/checked/not_readable")["path"], dir.to_str().unwrap());
    }
    let own = w.root.join("own tmp");
    std::fs::create_dir(&own).unwrap();
    w.set("TMPDIR", own.to_str().unwrap());
    for (rights, want) in [(0o333, "blocker/checked/not_readable"), (0o555, "blocker/checked/not_writable")] {
        mode(&own, rights);
        let r = w.doctor();
        mode(&own, 0o755);
        assert_eq!((r.is("access.temp", "machine", want)["path"].as_str(), r.code), (own.to_str(), 1));
    }
    let file = w.root.join("file");
    std::fs::write(&file, SECRET).unwrap();
    w.set("TMPDIR", file.to_str().unwrap());
    let r = w.doctor();
    let c = r.is("access.temp", "machine", "blocker/checked/not_a_directory");
    assert_eq!((r.code, &c["commands"]), (1, &json!([format!("ls -ld {}", file.display())])));
    let gone = w.root.join("no such tmp");
    w.set("TMPDIR", gone.to_str().unwrap());
    let r = w.doctor();
    let c = r.is("access.temp", "machine", "blocker/checked/missing").clone();
    w.follow(&w.app, &c);
    w.doctor().is("access.temp", "machine", "ok/checked/usable");
}

// ---- the repository ----

#[test]
fn a_broken_repository_is_not_none() {
    let mut w = World::new();
    let config = w.app.join(".git/config");
    let good = read(&config);
    std::fs::write(&config, format!("{good}[S3NT1NEL\n")).unwrap();
    let r = w.doctor();
    let c = r.is("repository", "", "blocker/checked/bad_git_config");
    assert!(c["reason"].as_str().unwrap().contains(&format!("line {}", good.lines().count() + 1)), "{c:#}");
    assert_eq!(r.code, 1);
    std::fs::write(&config, &good).unwrap();

    let head = w.app.join(".git/HEAD");
    let text = read(&head);
    std::fs::write(&head, "").unwrap();
    std::fs::create_dir_all(w.app.join("deep/er")).unwrap();
    let r = w.doctor_in(&w.app.join("deep/er"));
    let c = r.is("repository", "", "blocker/checked/damaged");
    assert_eq!(c["path"], w.app.to_str().unwrap());
    std::fs::write(&head, text).unwrap();

    // spruce's own config, with safe mode in it or not: only the line is told
    for (text, want) in [
        ("[journal]\ntoken = S3NT1NEL\n", "blocker/checked/bad_config"),
        ("[journal]\nmode = [\"S3NT1NEL\"]\n", "blocker/checked/bad_config"),
        ("safe = \"S3NT1NEL\"\n", "blocker/checked/bad_safe_policy"),
        ("safe = true\n[x]\ntoken = S3NT1NEL\n", "blocker/checked/bad_safe_policy"),
    ] {
        put(&w.app.join(".git/spruce/config.toml"), text);
        let r = w.doctor();
        r.is("repository", "", want);
        assert_eq!(r.code, 1);
        // the machine is still looked at
        r.is("git.version", "", "ok/checked/supported");
    }
    std::fs::remove_file(w.app.join(".git/spruce/config.toml")).unwrap();

    // a linked worktree whose repository was moved: the command mends it
    let tree = w.root.join("tree");
    w.git(&w.app, &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()]);
    let moved = w.root.join("moved");
    std::fs::rename(&w.app, &moved).unwrap();
    let r = w.doctor_in(&tree);
    let c = r.is("repository", "", "blocker/checked/broken_link").clone();
    w.follow(&moved, &c);
    w.doctor_in(&tree).is("repository", "", "ok/checked/open");

    w.set("GIT_DIR", w.root.join("nowhere").to_str().unwrap());
    w.doctor_in(&w.root).is("repository", "", "blocker/checked/damaged");
}

#[test]
fn a_repository_of_another_user() {
    let mut w = World::new();
    w.set("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1");
    let r = w.doctor();
    let c = r.is("repository", "", "blocker/checked/other_owner").clone();
    assert_eq!(c["commands"], json!([format!("git config --global --add safe.directory {}", w.app.display())]));
    assert_eq!(r.code, 1);
    // trusting it is the person's to do
    let config = read(&w.root.join("gitconfig"));
    w.fix().is("repository", "", "blocker/checked/other_owner");
    assert_eq!(read(&w.root.join("gitconfig")), config);
    w.follow(&w.root, &c);
    w.doctor().is("repository", "", "ok/checked/open");
}

/// What only this clone knows of its tasks: all sent, kept back, not sent yet, and changed on both sides.
#[test]
fn records_that_others_do_not_have() {
    const ID: &str = "repository.metadata";
    const T1: &str = "refs/spruce/branches/t1";
    let w = World::new();
    // a private repository on a host: records go there as they are
    on_a_host(&w);
    let bare = w.root.join("r.git").display().to_string();
    w.fake(
        "ssh",
        &ssh(&format!(
            "case \"$*\" in *receive-pack*) exec git receive-pack '{bare}';; esac\nexec git upload-pack '{bare}'"
        )),
    );
    w.fake("gh", PRIVATE);
    let adopt = |name: &str, more: &[&str]| {
        w.git(&w.app, &["branch", name, "origin/main"]);
        w.ok(&w.app, &[&["branch", "adopt", name, "--desc", SECRET], more].concat());
    };
    // as another program changes a record
    let edit = |text: &str| {
        let new = w.git(&w.app, &["commit-tree", "-p", T1, "-m", text, &format!("{T1}^{{tree}}")]);
        w.git(&w.app, &["update-ref", T1, &new]);
    };
    let looks = |want: &str, command: &str| {
        let before = state_of(&w);
        let r = w.doctor();
        r.is(ID, "", want);
        assert_eq!((r.code, r.commands(ID, "")), (0, vec![command.to_string()]));
        w.fix().is(ID, "", want);
        assert_eq!(state_of(&w), before, "neither doctor nor --fix sends or decides anything");
        r
    };
    adopt("t1", &["--push"]);
    w.doctor().is(ID, "", "ok/checked/sent");
    adopt("t2", &[]);
    looks("warning/checked/held", "spruce records");
    w.git(&w.app, &["update-ref", "-d", "refs/spruce/branches/t2"]);
    w.doctor().is(ID, "", "ok/checked/sent");

    w.git(&w.app, &["switch", "-q", "t1"]);
    edit("ours");
    let r = looks("warning/checked/unsent", "spruce push");
    w.follow(&w.app, r.check(ID, ""));
    w.doctor().is(ID, "", "ok/checked/sent");

    // (every command asks the remote anew)
    personal(&w, "[git]\nfetch_fresh_secs = 0\n");
    w.ok(&w.root, &["clone", "git@github.com:o/r.git", "mate"]);
    let mate = w.root.join("mate");
    w.git(&mate, &["switch", "-q", "-c", "t1", "origin/t1"]);
    w.ok(&mate, &["desc", "theirs"]);
    edit("ours again");
    w.ok(&w.app, &["branch", "list"]);
    let r = looks("warning/checked/conflict", "spruce records");
    assert_eq!((&r.json["records"]["conflicts"], &r.json["records"]["pending"]), (&json!(1), &json!(0)));
}

#[test]
fn a_repository_without_spruce_and_a_bare_one() {
    let w = World::empty();
    w.git(&w.root, &["init", "-q", "app"]);
    w.git(&w.app, &["remote", "add", "origin", "/no/such/place"]);
    let r = w.doctor();
    assert_eq!(r.code, 0, "nothing of spruce waits for its remote");
    r.is("remote.project", "", "warning/checked/missing");
    r.is("journal.mode", "", "-/not_applicable/not_applicable");
    let c = r.is("repository", "", "warning/checked/not_set_up").clone();
    assert_eq!(c["commands"], json!([format!("cd {} && spruce init", w.app.display())]));

    let bare = w.root.join("b.git");
    w.git(&w.root, &["init", "-q", "--bare", "b.git"]);
    let r = w.doctor_in(&bare);
    r.is("repository", "", "ok/checked/bare");
    r.is("driver.lock", "", "-/not_applicable/not_applicable");
    r.is("access.git", "", "ok/checked/usable");
    w.ok(&bare, &["merge-driver", "install"]);
    w.doctor_in(&bare).is("driver.lock", "", "ok/checked/installed");
}

#[test]
fn tracked_secrets_are_named_by_path_and_rule() {
    let w = World::new();
    std::fs::write(w.app.join(".env"), "TOKEN=S3NT1NEL\n").unwrap();
    std::fs::write(w.app.join("it's.pem"), "S3NT1NEL\n").unwrap();
    w.git(&w.app, &["add", "-f", ".env", "it's.pem"]);
    let r = w.doctor();
    assert_eq!(r.code, 0);
    let c = r.is("paths.secrets", "", "warning/checked/tracked").clone();
    assert_eq!(r.json["tracked_secrets"].as_array().unwrap().len(), 2, "{:#}", r.json["tracked_secrets"]);
    assert!(c["reason"].as_str().unwrap().contains("it's.pem"));
    // --fix does not touch the index, the command does and keeps the files
    let r = w.fix();
    r.is("paths.secrets", "", "warning/checked/tracked");
    w.follow(&w.app, &c);
    assert!(w.app.join(".env").exists() && w.app.join("it's.pem").exists());
    w.doctor().is("paths.secrets", "", "ok/checked/none");
}

// ---- merge drivers ----

#[test]
fn drivers_and_the_rules_that_ask_for_them() {
    let w = World::new();
    let set = |k: &str, v: &str| w.git(&w.app, &["config", k, v]);
    for (kind, key) in [("lock", "merge.spruce-lock"), ("code", "merge.spruce-code")] {
        let id = format!("driver.{kind}");
        let r = w.doctor();
        r.is(&id, "", "ok/checked/installed");
        r.is("attributes", "", "ok/checked/effective");
        // another version
        let other = w.root.join("other v'1");
        std::fs::create_dir_all(&other).unwrap();
        write_program(&other.join("spruce"), "echo 'spruce 0.1.0 (0123456789ab)'; echo S3NT1NEL");
        let quoted = other.join("spruce").display().to_string().replace('\'', "'\\''");
        set(&format!("{key}.driver"), &format!("'{quoted}' merge-driver {kind} %O %A %B %P"));
        let r = w.doctor();
        let c = r.is(&id, "", "warning/checked/other_version").clone();
        assert!(c["reason"].as_str().unwrap().contains("spruce 0.1.0 (0123456789ab)"));
        w.fix().is(&id, "", "warning/checked/other_version");
        w.follow(&w.app, &c);
        w.doctor().is(&id, "", "ok/checked/installed");
        // one that says nothing of itself
        write_program(&other.join("spruce"), "echo S3NT1NEL; exit 1");
        set(&format!("{key}.driver"), &format!("'{quoted}' merge-driver {kind} %O %A %B %P"));
        let r = w.fix();
        r.is(&id, "", "warning/incomplete/unknown");
        assert_eq!((r.code, r.repair(&id, "repository")["outcome"].as_str()), (0, Some("skipped")));
        // one that is not there
        set(&format!("{key}.driver"), &format!("'/no/such/spruce' merge-driver {kind} %O %A %B %P"));
        let r = w.doctor();
        assert_eq!(r.code, 1);
        let c = r.is(&id, "", "blocker/checked/unavailable").clone();
        assert_eq!(w.fix().repair(&id, "repository")["outcome"], "skipped");
        w.follow(&w.app, &c);
        // somebody's own: not told, not started, not changed
        let own = format!("touch {}/ran; S3NT1NEL %A", w.root.display());
        set(&format!("{key}.driver"), &own);
        let r = w.fix();
        r.is(&id, "", "warning/checked/changed");
        assert_eq!(r.repair(&id, "repository")["outcome"], "skipped");
        assert_eq!(w.git(&w.app, &["config", &format!("{key}.driver")]), own);
        assert!(!w.root.join("ran").exists());
        // none: put back, with the program that runs
        w.git(&w.app, &["config", "--remove-section", key]);
        let before = read(&w.app.join(".git/config"));
        let r = w.doctor();
        assert_eq!(r.commands(&id, ""), ["spruce doctor --fix"]);
        r.is(&id, "", "warning/checked/missing");
        let r = w.fix();
        r.is(&id, "", "ok/checked/installed");
        let done = r.repair(&id, "repository").clone();
        assert_eq!(done["outcome"], "repaired", "{done:#}");
        let restored = w.cmd("sh", &w.app).args(["-c", done["restore"].as_str().unwrap()]).status().unwrap();
        assert!(restored.success());
        assert_eq!(read(&w.app.join(".git/config")), before);
        w.fix();
        // only its name is gone: the program that is set stays
        w.git(&w.app, &["config", "--unset", &format!("{key}.name")]);
        let command = w.git(&w.app, &["config", &format!("{key}.driver")]);
        w.doctor().is(&id, "", "warning/checked/partial");
        w.fix().is(&id, "", "ok/checked/installed");
        assert_eq!(w.git(&w.app, &["config", &format!("{key}.driver")]), command);
        // a name of somebody's without a driver
        w.git(&w.app, &["config", "--unset", &format!("{key}.driver")]);
        set(&format!("{key}.name"), "S3NT1NEL");
        assert_eq!(w.fix().repair(&id, "repository")["outcome"], "skipped");
        w.ok(&w.app, &["merge-driver", "install"]);
    }
    // every change left a copy of what was there
    assert!(
        std::fs::read_dir(w.app.join(".git"))
            .unwrap()
            .flatten()
            .any(|f| { f.file_name().to_string_lossy().starts_with("config.spruce-backup-") })
    );
}

#[test]
fn the_rules_in_effect_are_those_that_count() {
    let w = World::new();
    let file = w.app.join(".gitattributes");
    let whole = read(&file);
    // (git reads the one in the index when there is none beside it)
    std::fs::remove_file(&file).unwrap();
    w.doctor().is("attributes", "", "ok/checked/effective");
    w.git(&w.app, &["rm", "-q", "--cached", ".gitattributes"]);
    let r = w.doctor();
    let c = r.is("attributes", "", "warning/checked/missing").clone();
    r.is("driver.lock", "", "ok/checked/installed");
    // the project's file is not --fix's to write
    let r = w.fix();
    assert_eq!(r.repair("attributes", "repository")["outcome"], "skipped");
    assert!(!file.exists());
    w.follow(&w.app, &c);
    assert_eq!(read(&file), whole);
    // some lines are missing
    std::fs::write(&file, whole.replace("*.py merge=spruce-code\n", "")).unwrap();
    let r = w.doctor();
    let why = r.is("attributes", "", "warning/checked/partial")["reason"].as_str().unwrap().to_string();
    assert!(why.contains("spruce-doctor.py"), "{why}");
    // a file further down takes a tracked file out
    std::fs::write(&file, &whole).unwrap();
    put(&w.app.join("sub/a.rs"), "fn a() {}\n");
    put(&w.app.join("sub/Cargo.lock"), "\n");
    w.git(&w.app, &["add", "-A"]);
    w.doctor().is("attributes", "", "ok/checked/effective");
    std::fs::write(w.app.join("sub/.gitattributes"), "*.rs !merge\n").unwrap();
    let r = w.doctor();
    let why = r.is("attributes", "", "warning/checked/partial")["reason"].as_str().unwrap().to_string();
    assert!(why.contains("sub/a.rs"), "{why}");
    // another rule is the project's choice
    std::fs::write(w.app.join("sub/.gitattributes"), "*.rs merge=S3NT1NEL\n").unwrap();
    let r = w.doctor();
    let why = r.is("attributes", "", "ok/checked/effective")["reason"].as_str().unwrap().to_string();
    assert!(why.contains("1 tracked file(s) have another rule"), "{why}");
}

// ---- agents ----

#[test]
fn agents_that_are_not_here_need_nothing() {
    let w = World::new();
    let r = w.doctor();
    for (a, ..) in AGENTS {
        r.is(&format!("agent.{a}"), "global", "-/not_applicable/not_applicable");
        assert!(
            r.find(&format!("agent.{a}.hooks"), "").is_none()
                && r.find(&format!("agent.{a}.instructions"), "").is_none()
        );
    }
    // a configuration is a sign of it, also without the program; Antigravity's folder is none of Gemini CLI's
    std::fs::create_dir_all(w.home.join(".codex")).unwrap();
    std::fs::create_dir_all(w.home.join(".gemini")).unwrap();
    let r = w.doctor();
    r.is("agent.codex", "global", "ok/checked/configured");
    r.is("agent.codex.hooks", "global", "warning/checked/missing");
    r.is("agent.gemini", "global", "-/not_applicable/not_applicable");
    // hooks of a project for an agent that is not here are in nobody's way
    install(&w, "cursor", "");
    let hooks = w.app.join(".cursor/hooks.json");
    std::fs::write(&hooks, read(&hooks).replace("spruce agent", "'/no/such/spruce' agent")).unwrap();
    let r = w.doctor();
    r.is("agent.cursor", "global", "-/not_applicable/not_applicable");
    r.is("agent.cursor.command", "project", "warning/checked/unavailable");
    assert_eq!(r.code, 0);
    // nor is a file with them that cannot be read, until the agent is here
    std::fs::write(&hooks, format!("{}S3NT1NEL", read(&hooks))).unwrap();
    let r = w.doctor();
    r.is("agent.cursor", "global", "-/not_applicable/not_applicable");
    r.is("agent.cursor.hooks", "project", "warning/checked/malformed");
    assert_eq!(r.code, 0);
    let w = w.with_agents();
    let r = w.doctor();
    r.is("agent.cursor.hooks", "project", "blocker/checked/malformed");
    assert_eq!(r.code, 1);
}

#[test]
fn claude_code_in_each_place() {
    in_each_place(AGENTS[0]);
}

#[test]
fn codex_in_each_place() {
    in_each_place(AGENTS[1]);
}

#[test]
fn gemini_cli_in_each_place() {
    in_each_place(AGENTS[2]);
}

#[test]
fn cursor_in_each_place() {
    in_each_place(AGENTS[3]);
}

fn in_each_place((a, config, skill, event): (&str, &str, &str, &str)) {
    let w = World::new().with_agents();
    let (hooks, text, run) =
        (format!("agent.{a}.hooks"), format!("agent.{a}.instructions"), format!("agent.{a}.command"));
    for (scope, flag, base) in places(&w) {
        let (config, skill) = (base.join(config), base.join(skill));
        // nothing anywhere: the user's place is offered
        let r = w.doctor();
        r.is(&format!("agent.{a}"), "global", "ok/checked/found");
        r.is(&hooks, "global", "warning/checked/missing");
        assert_eq!(r.commands(&hooks, "global"), [format!("spruce agent install {a} --global")]);
        // one place is enough
        install(&w, a, flag);
        let healthy = |when: &str| {
            let r = w.doctor();
            r.is(&hooks, scope, "ok/checked/complete");
            r.is(&run, scope, "ok/checked/available");
            r.is(&text, scope, "ok/checked/current");
            let mine = |c: &&Value| c["agent"] == a && c["severity"] != "ok";
            let bad: Vec<&Value> = r.json["checks"].as_array().unwrap().iter().filter(mine).collect();
            assert!(bad.is_empty(), "{a} {scope} {when}: {bad:#?}");
        };
        healthy("installed");
        let (good, current) = (read(&config), read(&skill));

        // the instructions: old ones as installed, changed, none of ours, none
        std::fs::write(&skill, OLD).unwrap();
        let r = w.doctor();
        r.is(&text, scope, "warning/checked/old");
        assert_eq!(r.check(&text, scope)["path"], skill.to_str().unwrap());
        assert_eq!(r.commands(&text, scope), ["spruce doctor --fix"]);
        for (mine, outcome) in [(format!("{OLD}\nS3NT1NEL\n"), "changed"), ("S3NT1NEL".into(), "malformed")] {
            std::fs::write(&skill, &mine).unwrap();
            let r = w.fix();
            let c = r.is(&text, scope, &format!("warning/checked/{outcome}")).clone();
            assert_eq!(r.repair(&text, scope)["outcome"], "skipped");
            assert_eq!(read(&skill), mine);
            w.follow(&w.app, &c);
            assert_eq!(read(&skill), current);
            // what the person wrote is still there, and hooks were not added
            let kept = skill.parent().unwrap().parent().unwrap();
            let copy = |e: std::fs::DirEntry| read_if(&e.path()).is_some_and(|t| t == mine);
            assert!(std::fs::read_dir(kept).unwrap().flatten().any(copy), "{a} {scope}");
            healthy(outcome);
        }
        std::fs::remove_file(&skill).unwrap();
        let c = w.doctor().is(&text, scope, "warning/checked/missing").clone();
        w.follow(&w.app, &c);
        healthy("instructions again");

        // the hooks: one missing, one changed, one twice, a broken file, a program that is gone
        let v: Value = serde_json::from_str(&good).unwrap();
        let mut less = v.clone();
        less["hooks"].as_object_mut().unwrap().remove(event);
        std::fs::write(&config, less.to_string()).unwrap();
        let r = w.doctor();
        let c = r.is(&hooks, scope, "warning/checked/partial");
        assert!(c["reason"].as_str().unwrap().contains(event), "{c:#}");
        assert_eq!(r.commands(&hooks, scope), ["spruce doctor --fix"]);

        let command = "\"command\": \"";
        std::fs::write(&config, good.replacen(command, &format!("{command}TOKEN=S3NT1NEL "), 1)).unwrap();
        let r = w.fix();
        let c = r.is(&hooks, scope, "warning/checked/changed").clone();
        assert_eq!(r.repair(&hooks, scope)["outcome"], "skipped");
        assert!(read(&config).contains(SECRET));
        w.follow(&w.app, &c);
        healthy("changed hooks");

        let mut twice = v.clone();
        let list = twice["hooks"][event].as_array_mut().unwrap();
        list.push(list[0].clone());
        std::fs::write(&config, twice.to_string()).unwrap();
        let c = w.doctor().is(&hooks, scope, "warning/checked/duplicate").clone();
        w.follow(&w.app, &c);
        healthy("doubled hooks");

        let broken = good.replacen("\"hooks\"", "S3NT1NEL \"hooks\"", 1);
        std::fs::write(&config, &broken).unwrap();
        let r = w.fix();
        let c = r.is(&hooks, scope, "blocker/checked/malformed");
        assert!(c["reason"].as_str().unwrap().contains("(line "), "{c:#}");
        assert_eq!((r.code, r.repair(&hooks, scope)["outcome"].as_str()), (1, Some("skipped")));
        assert_eq!(read(&config), broken);

        let program = if scope == "global" { format!("'{SPRUCE}'") } else { "spruce".into() };
        assert!(good.contains(&format!("{program} agent hook {a}")), "{good}");
        std::fs::write(
            &config,
            good.replace(&program, "'/no such/spruce'").replace("spruce agent", "'/no such/spruce' agent"),
        )
        .ok();
        let gone = read(&config).replace("'/no such/'/no such/spruce'", "'/no such/spruce'");
        std::fs::write(&config, gone).unwrap();
        let r = w.doctor();
        assert_eq!(r.code, 1);
        let c = r.is(&run, scope, "blocker/checked/unavailable").clone();
        w.follow(&w.app, &c);
        // (the project's then runs this program by its path)
        healthy("another program");
        install(&w, a, flag);

        w.ok(&w.app, &[&["agent", "uninstall", a][..], &flag.split_whitespace().collect::<Vec<_>>()].concat());
    }
    // both at once
    install(&w, a, "");
    install(&w, a, "--global");
    let r = w.doctor();
    let c = r.is(&format!("agent.{a}.duplicate"), "project", "warning/checked/duplicate").clone();
    assert_eq!(c["commands"], json!([format!("spruce agent uninstall {a}")]));
    w.follow(&w.app, &c);
    assert!(w.doctor().find(&format!("agent.{a}.duplicate"), "").is_none());
    w.ok(&w.app, &["agent", "uninstall", a, "--global"]);
    w.no_agent_was_started();
}

/// A configuration without anything of spruce's that cannot be read: told, left alone, and in nobody's way.
#[test]
fn a_broken_configuration_of_somebody_else() {
    for (a, config, ..) in AGENTS {
        let w = World::new().with_agents();
        let config = w.home.join(config);
        put(&config, "{\n  \"token\": S3NT1NEL\n}");
        let r = w.fix();
        let id = format!("agent.{a}.hooks");
        let c = r.is(&id, "global", "warning/checked/malformed");
        assert!(c["reason"].as_str().unwrap().contains("(line 2, column "), "{c:#}");
        assert_eq!((c["path"].as_str(), r.code), (config.to_str(), 0));
        assert_eq!(r.commands(&id, "global"), [format!("spruce agent install {a} --global")]);
        assert_eq!(r.repair(&id, "global")["outcome"], "skipped");
        assert_eq!(read(&config), "{\n  \"token\": S3NT1NEL\n}");
    }
}

/// Instructions from before `run`, `pr` and `sparse`, those of this version, and a copy somebody changed: doctor tells
/// them apart for every agent in every place, and --fix brings the commands to the old ones only.
#[test]
fn old_instructions_lack_what_came_after_them() {
    const LATER: [&str; 3] = ["spruce run", "spruce pr", "spruce sparse"];
    assert!(LATER.iter().all(|c| !OLD.contains(c)));
    let w = World::new().with_agents();
    for (a, _, skill, _) in AGENTS {
        for (scope, flag, base) in places(&w) {
            install(&w, a, flag);
            let (id, skill) = (format!("agent.{a}.instructions"), base.join(skill));
            let edited = read(&skill).replace("spruce sparse", SECRET);
            w.doctor().is(&id, scope, "ok/checked/current");
            std::fs::write(&skill, &edited).unwrap();
            w.fix().is(&id, scope, "warning/checked/changed");
            assert_eq!(read(&skill), edited, "{a} {scope}");
            std::fs::write(&skill, OLD).unwrap();
            let r = w.doctor();
            r.is(&id, scope, "warning/checked/old");
            assert_eq!(r.commands(&id, scope), ["spruce doctor --fix"]);
            w.fix().is(&id, scope, "ok/checked/current");
            let now = read(&skill);
            assert!(LATER.iter().all(|c| now.contains(c)), "{a} {scope}");
            w.ok(&w.app, &[&["agent", "uninstall", a][..], &flag.split_whitespace().collect::<Vec<_>>()].concat());
        }
    }
}

fn read_if(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

#[test]
fn local_settings_of_claude_code() {
    let w = World::new().with_agents();
    install(&w, "claude", "--local");
    let r = w.doctor();
    r.is("agent.claude.hooks", "local", "ok/checked/complete");
    r.is("agent.claude.instructions", "project", "ok/checked/current");
    let skill = w.app.join(".claude/skills/spruce/SKILL.md");
    std::fs::write(&skill, format!("{OLD}mine")).unwrap();
    let c = w.doctor().is("agent.claude.instructions", "project", "warning/checked/changed").clone();
    w.follow(&w.app, &c);
    let r = w.doctor();
    assert!(r.find("agent.claude.hooks", "project").is_none(), "the local hooks stay the only ones");
    r.is("agent.claude.instructions", "project", "ok/checked/current");
    // with those of the project, and with all three
    install(&w, "claude", "");
    let c = w.doctor().is("agent.claude.duplicate", "", "warning/checked/duplicate").clone();
    w.follow(&w.app, &c);
    let r = w.doctor();
    r.is("agent.claude.hooks", "project", "ok/checked/complete");
    r.is("agent.claude.instructions", "project", "ok/checked/current");
    assert!(r.find("agent.claude.duplicate", "").is_none() && r.find("agent.claude.hooks", "local").is_none());
    install(&w, "claude", "--local");
    install(&w, "claude", "--global");
    let c = w.doctor().is("agent.claude.duplicate", "", "warning/checked/duplicate").clone();
    assert_eq!(c["commands"], json!(["spruce agent uninstall claude --local", "spruce agent uninstall claude"]));
    w.follow(&w.app, &c);
    let r = w.doctor();
    r.is("agent.claude.hooks", "global", "ok/checked/complete");
    r.is("agent.claude.instructions", "global", "ok/checked/current");
    assert!(r.find("agent.claude.duplicate", "").is_none());
}

#[test]
fn homes_given_by_the_environment_and_programs_by_path() {
    let mut w = World::new().with_agents();
    for (k, a, file) in [("CLAUDE_CONFIG_DIR", "claude", "settings.json"), ("CODEX_HOME", "codex", "hooks.json")] {
        let dir = w.root.join(format!("{a} home"));
        w.set(k, dir.to_str().unwrap());
        install(&w, a, "--global");
        let r = w.doctor();
        let c = r.is(&format!("agent.{a}.hooks"), "global", "ok/checked/complete");
        assert_eq!(c["path"], dir.join(file).to_str().unwrap());
    }
    install(&w, "gemini", "--absolute");
    let r = w.doctor();
    r.is("agent.gemini.command", "project", "ok/checked/available");
    // another version in PATH, and by its path
    install(&w, "cursor", "");
    let other = w.fake("spruce", "echo 'spruce 0.1.0'");
    let r = w.doctor();
    r.is("agent.gemini.command", "project", "ok/checked/available");
    let c = r.is("agent.cursor.command", "project", "warning/checked/other_version");
    assert_eq!((c["path"].as_str(), &c["commands"]), (other.to_str(), &json!(["command -v spruce"])));
    // one that does not say which it is
    w.fake("spruce", "echo S3NT1NEL; exit 1");
    let r = w.doctor();
    r.is("agent.cursor.command", "project", "warning/incomplete/unknown");
    assert_eq!(
        (r.code, r.commands("agent.cursor.command", "project")),
        (0, vec![format!("{} --version", other.display())])
    );
    std::fs::remove_file(&other).unwrap();
    let r = w.doctor();
    assert_eq!(r.code, 1);
    r.is("agent.cursor.command", "project", "blocker/checked/unavailable");
    assert!(r.commands("agent.cursor.command", "project")[0].starts_with("export PATH="));
    // without a home nothing of the user's can be found
    w.set("HOME", "");
    w.doctor().is("agent.cursor", "global", "warning/incomplete/no_home");
    w.no_agent_was_started();
}

// ---- --fix ----

#[test]
fn fix_puts_back_what_was_installed_and_nothing_else() {
    let w = World::new().with_agents();
    let mut before = vec![];
    for (a, config, skill, event) in AGENTS {
        install(&w, a, "--global");
        let (config, skill) = (w.home.join(config), w.home.join(skill));
        let mut v: Value = serde_json::from_str(&read(&config)).unwrap();
        // settings and hooks of the person's own, in their order
        v["zeta"] = json!({ "token": SECRET });
        v["alpha"] = json!([1, 2]);
        let hooks = v["hooks"].as_object_mut().unwrap();
        hooks.remove(event);
        hooks.insert("Mine".into(), json!([{ "hooks": [{ "type": "command", "command": "S3NT1NEL" }] }]));
        std::fs::write(&config, serde_json::to_string(&v).unwrap()).unwrap();
        mode(&config, 0o600);
        std::fs::write(&skill, OLD).unwrap();
        before.push((a, event, config, skill, v));
    }
    let (refs, status) = (state_of(&w), w.git(&w.app, &["status", "--porcelain"]));
    let mut other = w.cmd("sleep", &w.app).arg("60").spawn().unwrap();
    let r = w.fix();
    assert!(other.try_wait().unwrap().is_none(), "a process of somebody else was stopped");
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!((r.code, &r.json["fixed"]), (0, &json!(true)), "{:#}", r.json["checks"]);
    for (a, event, config, skill, old) in &before {
        r.is(&format!("agent.{a}.hooks"), "global", "ok/checked/complete");
        r.is(&format!("agent.{a}.instructions"), "global", "ok/checked/current");
        let mut now: Value = serde_json::from_str(&read(config)).unwrap();
        let added = now["hooks"].as_object_mut().unwrap().remove(*event).unwrap().to_string();
        assert!(added.contains(&format!("'{SPRUCE}' agent hook {a}")), "called as the others are: {added}");
        assert_eq!(now.to_string(), old.to_string(), "{a}: nothing else changed, not even the order");
        assert_eq!(std::fs::metadata(config).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!read(skill).contains("0.1.0-only") && read(skill).contains("spruce sparse"));
        let done = r.repair(&format!("agent.{a}.hooks"), "global");
        assert_eq!((done["outcome"].as_str(), done["path"].as_str()), (Some("repaired"), config.to_str()));
        // the command puts back what was there, byte by byte
        let bytes = read(Path::new(done["backup"].as_str().unwrap()));
        assert_eq!(bytes, old.to_string());
    }
    assert_eq!(
        (state_of(&w), w.git(&w.app, &["status", "--porcelain"])),
        (refs, status),
        "the repository is as it was"
    );
    // the instructions three agents share are one file
    let shared = w.home.join(AGENTS[1].2);
    assert_eq!(r.repairs().iter().filter(|r| r["path"] == shared.to_str().unwrap()).count(), 1);

    // again: nothing to do, nothing written
    let files = listing(&w.home);
    let again = w.fix();
    assert_eq!((again.repairs().len(), listing(&w.home)), (0, files), "{:#}", again.json["repairs"]);

    for done in r.repairs() {
        let out = w.cmd("sh", &w.app).args(["-c", done["restore"].as_str().unwrap()]).output().unwrap();
        assert!(out.status.success(), "{done:#}");
    }
    for (_, _, config, skill, old) in &before {
        assert_eq!((read(config), read(skill)), (old.to_string(), OLD.to_string()));
    }
    w.no_agent_was_started();
}

/// Refs, config and settings of the repository and what its remote has.
fn state_of(w: &World) -> Vec<String> {
    let refs = |d: &Path| w.git(d, &["for-each-ref"]);
    let config = read_if(&w.app.join(".git/spruce/config.toml")).unwrap_or_default();
    vec![refs(&w.app), refs(&w.root.join("r.git")), config, read(&w.app.join(".git/config"))]
}

/// Every file with its size and time.
fn listing(dir: &Path) -> Vec<String> {
    let mut all = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let (p, m) = (e.path(), e.path().symlink_metadata().unwrap());
        all.push(format!("{} {} {:?}", p.display(), m.len(), m.modified().unwrap()));
        if m.is_dir() {
            all.extend(listing(&p));
        }
    }
    all.sort();
    all
}

#[test]
fn fix_leaves_tracked_files_links_and_comments() {
    let w = World::new().with_agents();
    install(&w, "claude", "");
    let (config, skill) = (w.app.join(".claude/settings.json"), w.app.join(".claude/skills/spruce/SKILL.md"));
    let less = |p: &Path, event: &str| {
        let mut v: Value = serde_json::from_str(&read(p)).unwrap();
        v["hooks"].as_object_mut().unwrap().remove(event);
        std::fs::write(p, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        read(p)
    };
    let text = less(&config, "Stop");
    std::fs::write(&skill, OLD).unwrap();
    w.git(&w.app, &["add", "-f", ".claude"]);
    let r = w.fix();
    for id in ["agent.claude.hooks", "agent.claude.instructions"] {
        let skipped = r.repair(id, "project");
        assert_eq!(skipped["outcome"], "skipped");
        assert!(skipped["reason"].as_str().unwrap().contains("git tracks it"), "{skipped:#}");
        assert_eq!(r.commands(id, "project"), ["spruce agent install claude"]);
    }
    assert_eq!((read(&config), read(&skill)), (text, OLD.to_string()));
    let c = r.check("agent.claude.instructions", "project").clone();
    w.follow(&w.app, &c);
    let r = w.doctor();
    r.is("agent.claude.hooks", "project", "ok/checked/complete");
    r.is("agent.claude.instructions", "project", "ok/checked/current");

    // a home that is kept in a repository of its own, and a link into one
    install(&w, "codex", "--global");
    let hooks = w.home.join(".codex/hooks.json");
    let text = less(&hooks, "Stop");
    w.git(&w.home, &["init", "-q"]);
    w.git(&w.home, &["add", "-f", ".codex/hooks.json"]);
    let r = w.fix();
    assert!(r.repair("agent.codex.hooks", "global")["reason"].as_str().unwrap().contains("git tracks it"));
    std::fs::remove_dir_all(w.home.join(".git")).unwrap();
    let there = w.root.join("dotfiles.json");
    std::fs::rename(&hooks, &there).unwrap();
    std::os::unix::fs::symlink(&there, &hooks).unwrap();
    let r = w.fix();
    assert!(r.repair("agent.codex.hooks", "global")["reason"].as_str().unwrap().contains("link"));
    assert_eq!(read(&there), text);
    assert!(hooks.is_symlink());

    // Gemini CLI allows comments, which would be lost
    install(&w, "gemini", "--global");
    let settings = w.home.join(".gemini/settings.json");
    w.doctor().is("agent.gemini.hooks", "global", "ok/checked/complete");
    let text = format!("// S3NT1NEL\n{}", less(&settings, "AfterAgent"));
    std::fs::write(&settings, &text).unwrap();
    let r = w.fix();
    r.is("agent.gemini.hooks", "global", "warning/checked/partial");
    assert!(r.repair("agent.gemini.hooks", "global")["reason"].as_str().unwrap().contains("comments"));
    assert_eq!(read(&settings), text);
}

#[test]
fn tracked_instructions_another_agent_uses_are_updated_by_its_command() {
    let w = World::new().with_agents();
    install(&w, "cursor", "");
    install(&w, "codex", "--global");
    let skill = w.app.join(AGENTS[1].2);
    let id = "agent.codex.instructions";
    let old = || {
        std::fs::write(&skill, OLD).unwrap();
        w.git(&w.app, &["add", "-f", ".agents"]);
        let r = w.fix();
        assert_eq!(r.repair(id, "project")["outcome"], "skipped");
        r.is(id, "project", "warning/checked/old").clone()
    };
    // uninstalling Codex here would leave the file to Cursor, as it is
    let c = old();
    assert_eq!(c["commands"], json!(["spruce agent install cursor"]));
    assert!(c["reason"].as_str().unwrap().contains("Cursor"), "{c:#}");
    w.follow(&w.app, &c);
    let r = w.doctor();
    r.is(id, "project", "ok/checked/current");
    r.is("agent.cursor.instructions", "project", "ok/checked/current");
    r.is("agent.codex.instructions", "global", "ok/checked/current");

    // Pi reads them too, though doctor has no checks of it
    w.ok(&w.app, &["agent", "install", "pi"]);
    w.ok(&w.app, &["agent", "uninstall", "cursor"]);
    let c = old();
    assert_eq!(c["commands"], json!(["spruce agent install pi"]));
    w.follow(&w.app, &c);
    w.doctor().is(id, "project", "ok/checked/current");

    // nobody's hooks are here: the file goes
    w.ok(&w.app, &["agent", "uninstall", "pi"]);
    put(&skill, "");
    let c = old();
    assert_eq!(c["commands"], json!(["spruce agent uninstall codex"]));
    w.follow(&w.app, &c);
    assert!(!skill.exists() && w.doctor().find(id, "project").is_none());
}

#[test]
fn one_repair_that_fails_does_not_stop_the_others() {
    if is_root() {
        return;
    }
    let w = World::new().with_agents();
    install(&w, "claude", "--global");
    install(&w, "codex", "--global");
    let (one, two) = (w.home.join(AGENTS[0].2), w.home.join(AGENTS[1].2));
    std::fs::write(&one, OLD).unwrap();
    std::fs::write(&two, OLD).unwrap();
    mode(one.parent().unwrap(), 0o555);
    let text = w.spruce(&w.app, &["doctor", "--fix"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    // (the two that have no hooks are left without)
    assert!(text.contains("--fix: 1 repaired, 2 skipped, 1 failed"), "{text}");
    std::fs::write(&two, OLD).unwrap();
    let r = w.fix();
    mode(one.parent().unwrap(), 0o755);
    let failed = r.repair("agent.claude.instructions", "global");
    assert_eq!((failed["outcome"].as_str(), &failed["restore"]), (Some("failed"), &Value::Null), "{failed:#}");
    r.is("agent.claude.instructions", "global", "warning/checked/old");
    assert_eq!(r.repair("agent.codex.instructions", "global")["outcome"], "repaired");
    r.is("agent.codex.instructions", "global", "ok/checked/current");
    assert_eq!(read(&one), OLD);
}

// ---- remotes ----

/// A remote on a host, reached with a fake ssh that says `err` and fails.
fn on_a_host(w: &World) {
    w.git(&w.app, &["remote", "set-url", "origin", "git@github.com:o/r.git"]);
}

/// The script of an ssh that answers `-G` and says something else otherwise.
fn ssh(says: &str) -> String {
    format!("case \" $* \" in *' -G '*) echo 'hostname github.com'; exit 0;; esac\n{says}")
}

#[test]
fn a_remote_that_cannot_be_read() {
    let w = World::new();
    w.doctor().is("remote.project", "", "ok/checked/reachable");
    on_a_host(&w);
    w.fake("gh", "echo '{\"visibility\": \"private\", \"private\": true}'");
    for (says, want, code) in [
        ("ssh: Could not resolve hostname github.com: Name or service not known", "blocker/checked/offline", 6),
        ("ssh: connect to host github.com port 22: Network is unreachable", "blocker/checked/offline", 6),
        ("ssh: connect to host github.com port 22: Connection timed out", "warning/incomplete/timeout", 0),
        ("git@github.com: Permission denied (publickey).", "blocker/checked/not_authorized", 6),
        ("Host key verification failed.", "blocker/checked/host_key", 6),
        ("ERROR: Repository not found.", "blocker/checked/missing_or_denied", 1),
        ("fatal: '/o/r.git' does not appear to be a git repository", "blocker/checked/missing", 1),
        ("something else", "warning/incomplete/unknown", 0),
    ] {
        w.fake("ssh", &ssh(&format!("echo \"{says} S3NT1NEL\" >&2; exit 255")));
        let before = state_of_clone(&w);
        let r = w.doctor();
        assert_eq!(r.code, code, "{says}");
        let c = r.is("remote.project", "repository", want);
        assert!(!c["commands"].as_array().unwrap().is_empty());
        assert_eq!(
            c["cause"],
            match want.rsplit('/').next().unwrap() {
                "offline" => json!("network"),
                "not_authorized" | "host_key" => json!("auth"),
                _ => Value::Null,
            }
        );
        assert_eq!(state_of_clone(&w), before, "no ref changed");
    }
    // with another blocker beside it, it is not only the network
    w.fake("ssh", &ssh("echo 'ssh: Could not resolve hostname x' >&2; exit 255"));
    w.git(&w.app, &["config", "merge.spruce-lock.driver", "'/no/spruce' merge-driver lock %O %A %B %P"]);
    let r = w.doctor();
    r.is("remote.project", "", "blocker/checked/offline");
    assert_eq!((r.code, r.json["error"]["kind"].as_str()), (1, Some("doctor_blocked")));
}

fn state_of_clone(w: &World) -> Vec<String> {
    vec![w.git(&w.app, &["for-each-ref"]), read(&w.app.join(".git/config"))]
}

#[test]
fn nobody_is_asked_for_a_login() {
    let mut w = World::new();
    on_a_host(&w);
    // what ssh is told, and that it has no terminal and no program to ask with
    let log = w.root.join("ssh.log");
    let tell = format!("echo \"$* askpass=$SSH_ASKPASS/$SSH_ASKPASS_REQUIRE\" >> '{}'; exit 255", log.display());
    w.fake("ssh", &ssh(&tell));
    w.set("SSH_ASKPASS", "/bin/S3NT1NEL");
    w.doctor();
    let said = read(&log);
    assert!(
        said.contains("BatchMode=yes") && said.contains("askpass=/never") && !said.contains("IdentityAgent"),
        "{said}"
    );
    // an agent that shows a window is not used, and what fails without it is not called a missing login
    let denied = "echo 'git@github.com: Permission denied (publickey).' >&2; exit 255";
    w.fake("ssh", &ssh(&format!("echo \"$*\" >> '{}'; {denied}", log.display())));
    w.set("SSH_AUTH_SOCK", "/home/x/.1password/agent.sock");
    std::fs::remove_file(&log).unwrap();
    let r = w.doctor();
    r.is("remote.project", "", "warning/incomplete/may_ask");
    r.is("publications", "", "warning/incomplete/unreachable");
    assert_eq!(r.json["publications"]["servers"][0]["error"], "may_ask");
    let said = read(&log);
    assert!(said.lines().all(|l| l.contains("BatchMode=yes") && l.contains("IdentityAgent=none")), "{said}");
    // a command of the person's own is left as it is
    w.set("GIT_SSH_COMMAND", format!("'{}'", w.fake("my-connect", denied).display()));
    w.doctor().is("remote.project", "", "blocker/checked/not_authorized");
}

#[test]
fn a_path_without_a_repository_and_no_remote() {
    let w = World::new();
    std::fs::rename(w.root.join("r.git"), w.root.join("moved.git")).unwrap();
    let r = w.doctor();
    r.is("remote.project", "", "blocker/checked/missing");
    assert_eq!(r.code, 1);
    let w = World::empty();
    w.ok(&w.root, &["init", "app", "--local-main"]);
    let r = w.doctor();
    r.is("remote.project", "", "-/not_applicable/not_applicable");
    r.is("journal.delivery", "", "ok/checked/never_sent");
    assert_eq!(r.code, 0);
}

// ---- the journal ----

/// `gh api repos/o/r` and `gh repo view github.com/o/r` in one.
const PUBLIC: &str =
    "echo '{\"nameWithOwner\": \"o/r\", \"visibility\": \"public\", \"private\": false, \"x\": \"S3NT1NEL\"}'";
const PRIVATE: &str = "echo '{\"nameWithOwner\": \"o/r\", \"visibility\": \"private\", \"private\": true}'";

fn personal(w: &World, text: &str) {
    put(&w.app.join(".git/spruce/config.toml"), text);
}

#[test]
fn where_the_journal_goes_and_who_sees_it() {
    let w = World::new();
    on_a_host(&w);
    w.fake("ssh", &ssh("exit 1"));
    // who sees it, and where the whole of it goes when a person says so
    for (gh, seen, delivery) in [
        (Some(PUBLIC), "ok/checked/public", "warning/checked/public"),
        (Some(PRIVATE), "ok/checked/private", "ok/checked/private"),
        (
            Some("echo 'gh: Not Found (HTTP 404) S3NT1NEL' >&2; exit 1"),
            "warning/incomplete/unknown",
            "warning/incomplete/unknown",
        ),
        (
            Some("echo '{\"visibility\": \"private\", \"private\": false}'"),
            "warning/incomplete/unknown",
            "warning/incomplete/unknown",
        ),
        (
            Some("echo 'please run: gh auth login' >&2; exit 4"),
            "warning/incomplete/no_login",
            "warning/incomplete/unknown",
        ),
        (None, "warning/incomplete/no_provider", "warning/incomplete/unknown"),
    ] {
        match gh {
            Some(s) => drop(w.fake("gh", s)),
            None => std::fs::remove_file(w.bin.join("gh")).unwrap(),
        }
        let private = delivery == "ok/checked/private";
        let who = delivery.rsplit('/').next().unwrap();
        // copies without text go anywhere; without a word of the person's all of it goes to a private repository only
        let copies = (format!("ok/checked/{who}"), "ok/checked/metadata", "metadata");
        let full = if private { "ok/checked/full" } else { "warning/checked/full_public" };
        let whole = (delivery.to_string(), full, "all");
        for (config, by, (delivery, content, push)) in [
            ("", "(by default)", if private { whole.clone() } else { copies.clone() }),
            ("[journal]\npush = \"all\"\n", "(set in the personal config)", whole),
            ("[journal]\npush = \"metadata\"\n", "(set in the personal config)", copies),
        ] {
            personal(&w, config);
            let r = w.doctor();
            r.is("visibility.project", "", seen);
            let mode = r.is("journal.mode", "", "ok/checked/normal")["reason"].as_str().unwrap().to_string();
            assert!(mode.contains(&format!("journal.push = {push} {by}")), "{mode}");
            r.is("journal.delivery", "", &delivery);
            let c = r.is("journal.content", "", content);
            assert_eq!(c["reason"].as_str().unwrap().contains("FULL CONTENT"), content.ends_with("full_public"));
            let j = &r.json["journal"];
            assert_eq!((&j["push"], &j["sent"]), (&json!(push), &json!(true)));
            assert_eq!(j["destination"], "git@github.com:o/r.git");
        }
        // and nothing
        for (config, mode) in [("[journal]\npush = \"none\"\n", "normal"), ("[journal]\nmode = \"local\"\n", "local")] {
            personal(&w, config);
            let r = w.doctor();
            r.is("journal.mode", "", &format!("ok/checked/{mode}"));
            r.is("journal.delivery", "", "ok/checked/never_sent");
            r.is("journal.content", "", "-/not_applicable/not_applicable");
            r.is("journal.unsent", "", "-/not_applicable/not_applicable");
            assert_eq!((&r.json["journal"]["sent"], &r.json["journal"]["visibility"]), (&json!(false), &Value::Null));
        }
        personal(&w, "[journal]\nenabled = false\n");
        w.doctor().is("journal.mode", "", "ok/checked/disabled");
    }
}

/// An ssh to a host that has the repository `r.git` of the test.
fn serving(w: &World) -> String {
    ssh(&format!("exec git upload-pack '{}'", w.root.join("r.git").display()))
}

#[test]
fn what_is_published_and_who_can_read_it() {
    let mut w = World::new();
    // a folder: nothing there, then a copy of a task that tells nothing
    let r = w.doctor();
    let c = r.is("publications", "repository", "ok/checked/none");
    assert!(c["commands"] == json!([]) && c["reason"].as_str().unwrap().contains("no journals or records of spruce"));
    w.ok(&w.app, &["start", "--name", "t1", "S3NT1NEL"]);
    w.ok(&w.app, &["push"]);
    let r = w.doctor();
    r.is("publications", "", "ok/checked/anonymous");
    assert_eq!(r.json["publications"]["servers"][0]["counts"]["tasks_anonymous"], 1);

    // a full journal is there: who can read it decides how bad that is
    w.git(&w.app, &["push", "-q", "origin", "HEAD:refs/spruce/journal/s1"]);
    let r = w.doctor();
    let c = r.is("publications", "", "warning/incomplete/may_be_exposed");
    assert!(c["reason"].as_str().unwrap().contains("who can read these is not known"), "{c:#}");
    on_a_host(&w);
    w.fake("ssh", &serving(&w));
    w.fake("gh", PUBLIC);
    let before = w.git(&w.root.join("r.git"), &["for-each-ref"]);
    let r = w.doctor();
    let c = r.is("publications", "", "warning/checked/exposed");
    let remove = "git push origin --delete refs/spruce/journal/s1";
    let why = c["reason"].as_str().unwrap();
    for says in ["origin is public (github.com/o/r)", "1 full journal(s)", "everybody can read these", remove] {
        assert!(why.contains(says), "{says}: {why}");
    }
    assert_eq!(r.json["publications"]["servers"][0]["cleanup"], json!([remove]));
    // whoever runs the commands it gives, as an agent may, deletes nothing
    assert_eq!(c["commands"], json!(["git ls-remote origin 'refs/spruce/*' 'refs/marks/*'"]));
    assert!(!r.json["recommended_next_commands"].to_string().contains("--delete"), "{:#}", r.json);
    w.follow(&w.app, c);
    w.fix();
    assert_eq!(w.git(&w.root.join("r.git"), &["for-each-ref"]), before);
    assert_eq!(r.code, 0, "it is in nobody's way");

    // those let in read them: that is what they are for
    w.fake("gh", PRIVATE);
    let r = w.doctor();
    let why = r.is("publications", "", "ok/checked/private")["reason"].as_str().unwrap().to_string();
    assert!(why.contains("before this repository is made public") && !why.contains("--delete"), "{why}");
    assert_eq!(r.json["publications"]["servers"][0]["cleanup"], json!([remove]));

    // pushes that go elsewhere: that is where it looks, and what its commands name
    let other = w.root.join("other.git");
    w.git(&w.root, &["init", "-q", "--bare", other.to_str().unwrap()]);
    w.git(&w.app, &["remote", "set-url", "--push", "origin", other.to_str().unwrap()]);
    w.doctor().is("publications", "", "ok/checked/none");
    w.git(&w.app, &["push", "-q", other.to_str().unwrap(), "HEAD:refs/spruce/journal/s1"]);
    let r = w.doctor();
    r.is("publications", "", "warning/incomplete/may_be_exposed");
    let look = format!("git ls-remote {} 'refs/spruce/*' 'refs/marks/*'", other.display());
    assert_eq!(r.commands("publications", ""), [look]);

    // who can read it is not said in time: what is there is told all the same, and not what a push will send, for that
    // asks again and waits longer
    w.git(&w.app, &["config", "--unset", "remote.origin.pushurl"]);
    w.fake("gh", "sleep 60");
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=8000;round_ms=60000");
    let r = w.report(&w.app, &["--json", "doctor"]);
    r.is("publications", "", "warning/incomplete/may_be_exposed");
    r.is("journal.mode", "", "ok/checked/normal");
    r.is("journal.delivery", "", "warning/incomplete/unknown");
    r.is("journal.content", "", "warning/incomplete/timeout");
    assert_eq!((&r.json["journal"]["push"], &r.json["journal"]["sent"]), (&Value::Null, &json!(true)));
    personal(&w, "[journal]\npush = \"metadata\"\n");
    let r = w.report(&w.app, &["--json", "doctor"]);
    r.is("journal.delivery", "", "ok/checked/unknown");
    r.is("journal.content", "", "ok/checked/metadata");
}

#[test]
fn copies_only_others_have_are_read_aside() {
    let mut w = World::new();
    w.ok(&w.root, &["clone", w.root.join("r.git").to_str().unwrap(), "mate"]);
    w.ok(&w.root.join("mate"), &["start", "--name", "t1", "T1"]);
    let state = |w: &World| (listing(&w.app.join(".git")), listing(&w.root.join("tmp")));
    let before = state(&w);
    let r = w.doctor();
    r.is("publications", "", "ok/checked/anonymous");
    let refs = r.json["publications"]["servers"][0]["refs"].as_array().unwrap().clone();
    assert!(refs.len() == 1 && refs[0]["kind"] == "tasks_anonymous" && refs[0]["checked"] == true, "{refs:?}");
    assert_eq!(state(&w), before, "nothing of it stays here");

    // not read in time: it is taken for the worse, and no command that deletes names it
    // (the server lists its refs, and takes forever to send what is in them)
    w.fake("slow-pack", "sleep 60");
    let config = w.root.join("gitconfig");
    std::fs::write(&config, read(&config) + "[uploadpack]\n\tpackObjectsHook = slow-pack\n").unwrap();
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=8000;round_ms=60000");
    let r = w.report(&w.app, &["--json", "doctor"]);
    let c = r.is("publications", "", "warning/incomplete/unread");
    assert!(c["reason"].as_str().unwrap().contains("1 not looked at: taken for the worse"), "{c:#}");
    let s = &r.json["publications"]["servers"][0];
    assert_eq!((&s["refs"][0]["kind"], &s["refs"][0]["checked"]), (&json!("tasks_full"), &json!(false)), "{s:#}");
    assert_eq!((&s["cleanup"], &r.json["publications"]["warning"]), (&json!([]), &Value::Null));
    assert_eq!(state(&w), before, "nor when it was stopped");
}

#[test]
fn records_that_stay_here_keep_the_journal_here() {
    let w = World::new();
    personal(&w, "records = \"local\"\n");
    let r = w.doctor();
    r.is("journal.delivery", "", "ok/checked/never_sent");
    r.is("journal.unsent", "", "-/not_applicable/not_applicable");
    r.is("repository.metadata", "", "ok/checked/local");
    assert_eq!(r.json["records"]["mode"], "local");
}

#[test]
fn a_journal_repository_of_its_own() {
    let w = World::new();
    // at a path
    let own = w.root.join("journal.git");
    w.git(&w.root, &["init", "-q", "--bare", own.to_str().unwrap()]);
    let remote = |url: &str| personal(&w, &format!("[journal]\nmode = \"remote\"\nremote = \"{url}\"\n"));
    remote(own.to_str().unwrap());
    let r = w.doctor();
    r.is("journal.mode", "", "ok/checked/remote");
    r.is("remote.journal", "", "ok/checked/reachable");
    r.is("visibility.journal", "", "-/not_applicable/not_applicable");
    r.is("journal.delivery", "", "ok/checked/path");
    assert!(!w.app.join(".git/spruce/journal-remotes").exists(), "nothing is made by looking");
    // on a host: the project's repository is private, this one is not
    remote("git@github.com:o/journal.git");
    w.fake("ssh", &ssh("echo 'Permission denied (publickey).' >&2; exit 255"));
    w.fake("gh", &format!("case \"$*\" in *o/journal*) {PUBLIC};; *) {PRIVATE};; esac"));
    let r = w.doctor();
    r.is("remote.project", "", "ok/checked/reachable");
    r.is("remote.journal", "", "blocker/checked/not_authorized");
    r.is("visibility.journal", "", "warning/checked/public");
    r.is("journal.delivery", "", "warning/checked/public");
    r.is("journal.content", "", "warning/checked/full_public");
    assert_eq!((r.code, r.json["journal"]["mode"].as_str()), (6, Some("remote")));
    // what is set cannot be used: told in general words
    for (config, want) in [
        ("[journal]\nmode = \"S3NT1NEL\"\n".to_string(), "blocker/checked/bad_mode"),
        ("[journal]\nmode = \"remote\"\n".into(), "blocker/checked/bad_remote"),
        ("[journal]\nmode = \"remote\"\nremote = \"https://u:S3NT1NEL@h/o/r\"\n".into(), "blocker/checked/bad_remote"),
        (
            format!("[journal]\nmode = \"remote\"\nremote = \"{}\"\n", w.root.join("r.git").display()),
            "blocker/checked/remote_is_project",
        ),
        ("[journal]\npush = \"S3NT1NEL\"\n".into(), "warning/checked/bad_push"),
    ] {
        personal(&w, &config);
        let r = w.doctor();
        r.is("journal.mode", "", want);
        r.is("journal.delivery", "", "ok/checked/never_sent");
        assert_eq!(r.code, i32::from(want.starts_with("blocker")));
    }
    // git's config leads the address to another place than the one that is set
    remote("https://github.com/o/journal");
    w.git(&w.app, &["config", "url./elsewhere/S3NT1NEL.insteadOf", "https://github.com/o/journal"]);
    let r = w.doctor();
    r.is("journal.mode", "", "blocker/checked/remote_substituted");
    r.is("journal.delivery", "", "ok/checked/never_sent");
    r.is("remote.journal", "", "-/not_applicable/not_applicable");
    assert_eq!((r.code, r.commands("journal.mode", "")), (1, vec!["spruce journal sources".to_string()]));
    w.git(&w.app, &["config", "--remove-section", "url./elsewhere/S3NT1NEL"]);
    // only the person says where journals go
    personal(&w, "");
    put(&w.app.join(".spruce/config.toml"), "[journal]\nmode = \"remote\"\nremote = \"git@github.com:o/x.git\"\n");
    let r = w.doctor();
    let why = r.is("journal.mode", "", "blocker/checked/bad_remote")["reason"].as_str().unwrap().to_string();
    assert!(why.contains("only taken from your own settings"), "{why}");
}

/// The journal's own repository is asked as the project's is, and each answer is told of it alone.
#[test]
fn what_is_said_of_the_journal_repository() {
    let mut w = World::new();
    personal(&w, "[journal]\nmode = \"remote\"\nremote = \"git@github.com:o/journal.git\"\n");
    w.fake("gh", PRIVATE);
    for (says, want, code) in [
        ("ssh: Could not resolve hostname x", "blocker/checked/offline", 6),
        ("Host key verification failed.", "blocker/checked/host_key", 6),
        ("fatal: '/x' does not appear to be a git repository", "blocker/checked/missing", 1),
        ("ssh: connect to host x port 22: Connection timed out", "warning/incomplete/timeout", 0),
    ] {
        w.fake("ssh", &ssh(&format!("echo \"{says} S3NT1NEL\" >&2; exit 255")));
        let r = w.doctor();
        r.is("remote.journal", "", want);
        r.is("remote.project", "", "ok/checked/reachable");
        assert_eq!(r.code, code, "{says}");
    }
    w.fake("ssh", &ssh("echo 'Permission denied (publickey).' >&2; exit 255"));
    w.set("SSH_AUTH_SOCK", "/home/x/.1password/agent.sock");
    w.doctor().is("remote.journal", "", "warning/incomplete/may_ask");
    for (gh, want) in [
        ("echo 'gh: Not Found (HTTP 404) S3NT1NEL' >&2; exit 1", "warning/incomplete/unknown"),
        ("echo 'please run: gh auth login' >&2; exit 4", "warning/incomplete/no_login"),
        ("", "warning/incomplete/no_provider"),
        ("sleep 60", "warning/incomplete/timeout"),
    ] {
        if gh.is_empty() {
            std::fs::remove_file(w.bin.join("gh")).unwrap();
        } else {
            w.fake("gh", gh);
        }
        if gh == "sleep 60" {
            w.set("SPRUCE_TEST_DOCTOR", "probe_ms=4000;round_ms=60000");
        }
        let r = w.report(&w.app, &["--json", "doctor"]);
        r.is("visibility.journal", "", want);
        r.is("journal.delivery", "", "warning/incomplete/unknown");
    }
}

/// Both remotes in the way at once: only the network and the login make 6, another blocker beside them 1.
#[test]
fn blockers_of_two_remotes() {
    let w = World::new();
    on_a_host(&w);
    w.fake("gh", PRIVATE);
    personal(&w, "[journal]\nmode = \"remote\"\nremote = \"git@github.com:o/journal.git\"\n");
    let offline = "echo 'ssh: Could not resolve hostname x' >&2; exit 255";
    for (journal, want, code) in [
        ("Permission denied (publickey).", "blocker/checked/not_authorized", 6),
        ("ERROR: Repository not found.", "blocker/checked/missing_or_denied", 1),
        ("S3NT1NEL", "warning/incomplete/unknown", 6),
    ] {
        w.fake("ssh", &ssh(&format!("case \"$*\" in *o/journal*) echo '{journal}' >&2; exit 255;; esac\n{offline}")));
        let r = w.doctor();
        r.is("remote.project", "", "blocker/checked/offline");
        r.is("remote.journal", "", want);
        let kind = if code == 6 { "doctor_network" } else { "doctor_blocked" };
        assert_eq!((r.code, r.json["error"]["kind"].as_str()), (code, Some(kind)), "{journal}");
    }
}

#[test]
fn room_the_journals_take() {
    let w = World::new();
    let ok = "ok/checked/measured";
    w.ok(&w.app, &["journal", "record", "--session", "s1", "--type", "note", "--no-snapshot"]);
    w.doctor().is("journal.space", "", ok);
    for (config, want, commands) in [
        ("prune_max_bytes = 1", "warning/checked/over_limit", vec!["spruce journal prune --auto --dry-run"]),
        ("prune_max_bytes = 1073741824", ok, vec![]),
        ("prune_max_bytes = \"S3NT1NEL\"", "warning/checked/bad_settings", vec![]),
        ("prune_after = \"S3NT1NEL\"", "warning/checked/bad_settings", vec![]),
    ] {
        personal(&w, &format!("[journal]\n{config}\n"));
        let before = state_of(&w);
        let r = w.doctor();
        r.is("journal.space", "", want);
        assert_eq!((r.code, r.commands("journal.space", "")), (0, commands.iter().map(|c| c.to_string()).collect()));
        w.fix().is("journal.space", "", want);
        assert_eq!(state_of(&w), before, "{config}: nothing is pruned");
    }
}

/// Lines of a Claude Code transcript.
fn line(kind: &str, id: &str, text: &str) -> String {
    let content = if kind == "user" { json!(text) } else { json!([{ "type": "text", "text": text }]) };
    let message = json!({ "role": kind, "id": id, "model": "m", "content": content,
                          "usage": { "input_tokens": 3, "output_tokens": 4 } });
    json!({ "type": kind, "uuid": id, "timestamp": "2026-12-20T10:00:00Z", "message": message }).to_string() + "\n"
}

/// A step told to spruce as Claude Code tells it. Never the end of a turn: that leaves a process behind
/// (`agent flush --delay 3`) which writes to the journal seconds later, in the middle of what the test looks at.
fn hook(w: &World, payload: Value) {
    use std::io::Write;
    assert_ne!(payload["hook_event_name"], "Stop", "its late flush would race with the test");
    let mut c = w.cmd(SPRUCE, &w.app).args(["agent", "hook", "claude"]).stdin(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    assert!(c.wait().unwrap().success());
}

#[test]
fn steps_that_wait_are_missing_and_were_not_sent_are_three_counts() {
    let mut w = World::new();
    let counts = |w: &World| {
        let r = w.doctor();
        let j = &r.json["journal"];
        let waiting = r.json["unrecorded"][0]["pending"].as_u64().unwrap();
        let of = |k: &str| j[k].as_u64().unwrap_or(99);
        ([waiting, of("unrecorded_steps"), of("affected_subagents"), of("affected_sessions"), of("unsent_sessions")], r)
    };
    assert_eq!(counts(&w).0, [0, 0, 0, 0, 0]);
    let t = w.root.join("s1.jsonl");
    std::fs::write(&t, line("user", "u1", "One") + &line("assistant", "a1", "Done one")).unwrap();
    let ev = |name: &str, more: Value| {
        let mut v = json!({ "session_id": "s1", "cwd": w.app, "transcript_path": t, "hook_event_name": name });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    };
    hook(&w, ev("SessionStart", json!({ "source": "startup" })));
    hook(&w, ev("UserPromptSubmit", json!({ "prompt": "One" })));
    hook(&w, ev("SessionEnd", json!({ "reason": "other" })));
    w.ok(&w.app, &["journal", "resync", "--all"]);
    let (base, r) = counts(&w);
    assert_eq!(base[..4], [0, 0, 0, 0]);
    r.is("journal.transcripts", "", "ok/checked/complete");

    // steps the hooks did not see: a turn that ended, and a line that is still being written
    let more = line("user", "u2", "Two S3NT1NEL") + &line("assistant", "a2", "Done two") + "{\"type\": \"assist";
    std::fs::write(&t, read(&t) + &more).unwrap();
    let files = listing(&w.app.join(".git"));
    let (now, r) = counts(&w);
    assert_eq!(now, [0, 2, 0, 1, base[4]], "{:#}", r.json["journal"]);
    let c = r.is("journal.transcripts", "", "warning/checked/missing_steps").clone();
    assert_eq!(c["commands"], json!(["spruce journal resync --all"]));
    let r = w.fix();
    assert_eq!(r.json["journal"]["unrecorded_steps"], 2, "--fix imports nothing");
    assert_eq!(listing(&w.app.join(".git")), files, "looking changed nothing");
    w.follow(&w.app, &c);
    assert_eq!(counts(&w).0[..4], [0, 0, 0, 0]);

    // a subagent whose work is not counted
    let sub = w.root.join("agent-1.jsonl");
    std::fs::write(&sub, line("user", "x1", "Look")).unwrap();
    hook(&w, ev("SubagentStop", json!({ "agent_transcript_path": sub })));
    std::fs::write(&sub, read(&sub) + &line("assistant", "x2", "Seen")).unwrap();
    let (now, r) = counts(&w);
    assert_eq!(now[..4], [0, 0, 1, 1], "{:#}", r.json["journal"]);
    w.ok(&w.app, &["journal", "resync", "--all"]);
    assert_eq!(counts(&w).0[..4], [0, 0, 0, 0]);

    // one that waits: only there; doctor does not write it
    w.set("SPRUCE_TEST_JOURNAL", "publish=enospc");
    let args = ["journal", "record", "--session", "s2", "--type", "note", "--no-snapshot"];
    assert!(w.spruce(&w.app, &args).status.success());
    w.env.clear();
    for _ in 0..2 {
        let (now, r) = counts(&w);
        assert_eq!(now[..4], [1, 0, 0, 0]);
        r.is("journal.queue", "", "warning/checked/waiting");
    }
    w.ok(&w.app, &["status"]);
    assert_eq!(counts(&w).0[0], 0);
    // one that could not even wait is lost: told, and none of the counts
    w.set("SPRUCE_TEST_JOURNAL", "queue=enospc;publish=enospc");
    w.spruce(&w.app, &["journal", "record", "--session", "s2", "--type", "note", "--no-snapshot"]);
    w.env.clear();
    let (now, r) = counts(&w);
    assert_eq!(now[..4], [0, 0, 0, 0]);
    let c = r.is("journal.queue", "", "warning/checked/skipped");
    assert_eq!((&c["commands"], &r.json["unrecorded"][0]["skipped"]), (&json!(["spruce journal"]), &json!(1)));

    // what is in the journal and was not sent; the push sends it
    let before = counts(&w).0[4];
    w.ok(&w.app, &["journal", "record", "--session", "s3", "--type", "note", "--no-snapshot"]);
    let (now, r) = counts(&w);
    assert_eq!((now[..4].to_vec(), now[4]), (vec![0; 4], before + 1));
    let c = r.is("journal.unsent", "", "warning/checked/unsent").clone();
    assert_eq!(c["commands"], json!(["spruce push"]));

    // the history is gone: nothing is known, which is not that nothing is missing
    std::fs::remove_file(&t).unwrap();
    let r = w.doctor();
    r.is("journal.transcripts", "", "warning/incomplete/unavailable");
    assert_eq!(r.json["journal"]["unchecked_sessions"], 1);
}

// ---- signing ----

/// A machine whose git config says what `config` does, with fakes of the key stores.
fn signing(config: &str) -> World {
    let w = World::new();
    let file = w.root.join("gitconfig");
    std::fs::write(&file, read(&file) + config).unwrap();
    std::fs::create_dir_all(w.home.join(".gnupg/private-keys-v1.d")).unwrap();
    w
}

#[test]
fn keys_of_gpg() {
    const ON: &str = "[commit]\n\tgpgsign = true\n[user]\n\tsigningkey = S3NT1NEL\n";
    const GRIP: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
    let list = |validity: &str, caps: &str| {
        format!(
            "echo 'pub:{validity}:255:22:S3NT1NEL:1:::u:::{caps}:::'; echo 'grp:::::::::{GRIP}:'; echo S3NT1NEL >&2"
        )
    };
    let info = |what: &str| format!("echo 'S KEYINFO {GRIP} {what} - - -'; echo OK");
    let (fine, no_agent) = (list("u", "scESC"), "exit 2".to_string());
    for (gpg, agent, file, want) in [
        (&fine, info("D - - 1 P"), None, "ok/checked/ready"),
        (&fine, info("D - - - C"), None, "ok/checked/ready"),
        (&fine, info("D - - - P"), None, "warning/checked/locked"),
        (&fine, info("T - - - -"), None, "warning/incomplete/unknown"),
        (&fine, no_agent.clone(), Some("(21:protected-private-key S3NT1NEL"), "warning/checked/locked"),
        (&fine, no_agent.clone(), Some("(11:private-key S3NT1NEL"), "ok/checked/ready"),
        (&fine, no_agent.clone(), Some("(20:shadowed-private-key"), "warning/incomplete/unknown"),
        (&fine, no_agent.clone(), None, "blocker/checked/missing"),
        (&list("e", "scESC"), info("D - - 1 P"), None, "blocker/checked/missing"),
        (&list("u", "cC"), info("D - - 1 P"), None, "blocker/checked/missing"),
        (
            &"echo 'gpg: error reading key: S3NT1NEL' >&2; exit 2".to_string(),
            no_agent.clone(),
            None,
            "blocker/checked/missing",
        ),
    ] {
        let w = signing(ON);
        // it is never asked to sign, to start an agent or to ask
        let guard = "case \"$*\" in *sign*|*-bsau*) exit 99;; *--no-autostart*) ;; *) exit 98;; esac\n";
        w.fake("gpg", &format!("{guard}{gpg}"));
        w.fake("gpg-connect-agent", &format!("{guard}{agent}"));
        if let Some(f) = file {
            put(&w.home.join(format!(".gnupg/private-keys-v1.d/{GRIP}.key")), f);
        }
        let r = w.doctor();
        r.is("signing", "repository", want);
        assert_eq!(r.code, i32::from(want.starts_with("blocker")), "{want}");
    }
    // without a ring of keys none is made; a program of another kind is not asked
    let w = signing(ON);
    std::fs::remove_dir_all(w.home.join(".gnupg")).unwrap();
    w.fake("gpg", "mkdir \"$HOME/.gnupg\"");
    w.doctor().is("signing", "", "blocker/checked/missing");
    assert!(!w.home.join(".gnupg").exists());
    let w = signing(&format!("{ON}[gpg]\n\tprogram = my-signer\n"));
    let ran = w.root.join("ran");
    w.doctor().is("signing", "", "blocker/checked/missing");
    w.fake("my-signer", &format!("touch '{}'", ran.display()));
    w.doctor().is("signing", "", "warning/incomplete/unknown");
    assert!(!ran.exists());
    for format in ["x509", "S3NT1NEL"] {
        signing(&format!("{ON}[gpg]\n\tformat = {format}\n")).doctor().is("signing", "", "warning/incomplete/unknown");
    }
    // a store that does not answer
    let mut w = signing(ON);
    w.fake("gpg", "sleep 60");
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=1500;round_ms=60000");
    w.report(&w.app, &["--json", "doctor"]).is("signing", "", "warning/incomplete/timeout");
    // a key that is set and not needed is in nobody's way
    let w = signing("[user]\n\tsigningkey = S3NT1NEL\n");
    w.fake("gpg", "exit 2");
    let r = w.doctor();
    r.is("signing", "", "warning/checked/missing");
    assert_eq!(r.code, 0);
}

#[test]
fn keys_of_ssh() {
    let on =
        |key: &str| format!("[commit]\n\tgpgsign = true\n[gpg]\n\tformat = ssh\n[user]\n\tsigningkey = \"{key}\"\n");
    const PUB: &str = "ssh-ed25519 AAAAS3NT1NEL me";
    let locked = "echo 'Load key: incorrect passphrase supplied to decrypt private key S3NT1NEL' >&2; exit 255";
    let open = "echo 'ssh-ed25519 AAAAS3NT1NEL'";
    let (held, empty, none) = (format!("echo '{PUB}'"), "echo 'The agent has no identities.'; exit 1", "exit 2");
    for (key, agent, keygen, files, want) in [
        ("key::ssh-ed25519 AAAAS3NT1NEL", held.as_str(), locked, "", "ok/checked/ready"),
        (PUB, empty, locked, "", "blocker/checked/missing"),
        ("~/k.pub", none, locked, "pub", "blocker/checked/missing"),
        ("~/k.pub", none, locked, "pub key", "warning/checked/locked"),
        ("~/k.pub", &held, locked, "pub key", "ok/checked/ready"),
        ("~/k", none, locked, "key", "warning/checked/locked"),
        ("~/k", &held, locked, "key", "warning/incomplete/unknown"),
        ("~/k", none, open, "key", "ok/checked/ready"),
        ("~/k", none, "echo 'S3NT1NEL permissions are too open' >&2; exit 255", "key", "warning/incomplete/unknown"),
        ("~/k", none, open, "", "blocker/checked/missing"),
        ("key::sk-ssh-ed25519@openssh.com AAAA", none, open, "", "warning/incomplete/unknown"),
        ("", none, open, "", "blocker/checked/missing"),
    ] {
        let w = signing(&on(key));
        w.fake("ssh-add", &format!("[ \"$*\" = -L ] || exit 99\n{agent}"));
        w.fake("ssh-keygen", &format!("case \"$*\" in *sign*) exit 99;; esac\n{keygen}"));
        if files.contains("pub") {
            put(&w.home.join("k.pub"), PUB);
        }
        if files.contains("key") {
            put(&w.home.join("k"), "-----BEGIN OPENSSH PRIVATE KEY-----\nS3NT1NEL\n");
        }
        let r = w.doctor();
        r.is("signing", "repository", want);
        if want.ends_with("locked") {
            assert_eq!(r.commands("signing", ""), [format!("ssh-add {}", w.home.join("k").display())]);
        }
    }
}

/// Without `user.signingkey` git finds the key in other ways, which are not run.
#[test]
fn a_key_nobody_names() {
    let on = "[commit]\n\tgpgsign = true\n[gpg]\n\tformat = ssh\n";
    signing(on).doctor().is("signing", "", "blocker/checked/missing");
    let w = signing(&format!("{on}[gpg \"ssh\"]\n\tdefaultKeyCommand = touch S3NT1NEL-ran\n"));
    w.doctor().is("signing", "", "warning/incomplete/unknown");
    assert!(!w.app.join("S3NT1NEL-ran").exists());
    // no signing at all, and one that is switched off
    for config in ["", "[commit]\n\tgpgsign = false\n"] {
        signing(config).doctor().is("signing", "", "ok/checked/unconfigured");
    }
}

// ---- time ----

/// Whether a process is still there.
fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success()
}

#[test]
fn what_takes_too_long_is_stopped_and_the_rest_is_told() {
    let mut w = World::new();
    on_a_host(&w);
    let pids = w.root.join("pids");
    // each leaves a child behind, which has to go too; the test's own process is not theirs to stop
    let slow = format!("sleep 60 & echo $! >> '{0}'; echo $$ >> '{0}'; echo S3NT1NEL >&2; wait", pids.display());
    w.fake("ssh", &ssh(&slow));
    w.fake("gh", &slow);
    let mut other = w.cmd("sleep", &w.root).arg("60").spawn().unwrap();
    // (long enough for each to begin, and for the quick ones to end: macOS looks at a new script for a while before it
    // runs, and other tests run as well. One after the other they would take 11 seconds)
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=4000");
    let start = Instant::now();
    let r = w.report(&w.app, &["--json", "doctor"]);
    let took = start.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!(r.code, 0);
    r.is("remote.project", "", "warning/incomplete/timeout");
    r.is("visibility.project", "", "warning/incomplete/timeout");
    r.is("attributes", "", "ok/checked/effective");
    r.is("journal.transcripts", "", "ok/checked/complete");
    assert_eq!(r.check("publications", "")["status"], "incomplete");
    std::thread::sleep(Duration::from_millis(200));
    let started = read(&pids);
    assert!(started.lines().count() >= 4 && started.lines().all(|p| !alive(p)), "{started}");
    assert!(other.try_wait().unwrap().is_none(), "a process of somebody else was stopped");
    other.kill().unwrap();
    other.wait().unwrap();

    // the time for all of it is over before that of one: nothing is lost of what was found by then
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=60000;round_ms=4000");
    let start = Instant::now();
    let r = w.report(&w.app, &["--json", "doctor"]);
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    r.is("remote.project", "", "warning/incomplete/timeout");
    r.is("git.version", "", "ok/checked/supported");
    assert!(read(&pids).lines().all(|p| !alive(p)));
}

#[test]
fn a_git_that_hangs_holds_nothing_up() {
    let mut w = World::empty();
    w.fake("git", "sleep 60");
    // (each question ends by its own limit, not by the one for all; a busy machine may take long to start a program)
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=300;round_ms=60000");
    let start = Instant::now();
    let r = w.report(&w.root, &["--json", "doctor"]);
    assert!(start.elapsed() < Duration::from_secs(30), "{:?}", start.elapsed());
    r.is("git.version", "", "warning/incomplete/timeout");
    r.is("repository", "", "warning/incomplete/timeout");
    r.is("spruce.path", "", "ok/checked/same");
    assert_eq!(r.code, 0);
}

/// A git that hangs, or fails, only for some questions: exactly their checks are not finished.
#[test]
fn a_git_that_hangs_at_some_questions() {
    let mut w = World::new();
    let git = w.bin.join("git").canonicalize().unwrap();
    // (spruce asks git for its folder and starts the one there: that is this one too)
    let here = format!("[ \"$*\" != --exec-path ] || {{ echo '{}'; exit; }}", w.bin.display());
    let on = |what: &str, then: &str| {
        w.fake("git", &format!("{here}\ncase \" $* \" in {what}) {then};; esac\nexec '{}' \"$@\"", git.display()));
    };
    on("*' ls-files '*", "echo S3NT1NEL >&2; exit 128");
    let r = w.doctor();
    r.is("paths.secrets", "", "warning/incomplete/unknown");
    r.is("repository.metadata", "", "ok/checked/sent");
    on("*' check-attr '*|*'merge\\.spruce-'*|*' ls-files '*|*' for-each-ref '*|*' cat-file '*", "sleep 60");
    w.set("SPRUCE_TEST_DOCTOR", "probe_ms=4000;round_ms=60000");
    let r = w.report(&w.app, &["--json", "doctor"]);
    for id in [
        "journal.transcripts",
        "journal.unsent",
        "attributes",
        "driver.lock",
        "driver.code",
        "paths.secrets",
        "repository.metadata",
        "journal.queue",
    ] {
        r.is(id, "", "warning/incomplete/timeout");
    }
    r.is("repository", "", "ok/checked/open");
    r.is("remote.project", "", "ok/checked/reachable");
    assert_eq!(r.code, 0);
}

#[test]
fn slow_probes_run_at_the_same_time() {
    let w = World::new();
    on_a_host(&w);
    // each waits for the other two before it answers: one after the other, none would in time
    let meet = |me: &str| {
        let here = |who: &str| format!("'{}/{who}.here'", w.root.display());
        let all: Vec<String> = ["ssh", "gh", "spruce"].iter().map(|who| format!("[ -e {} ]", here(who))).collect();
        format!("touch {}; until {}; do sleep 0.05; done", here(me), all.join(" && "))
    };
    w.fake("ssh", &ssh(&format!("{}; exit 1", meet("ssh"))));
    w.fake("gh", &format!("{}; {PRIVATE}", meet("gh")));
    w.fake("spruce", &format!("{}; echo 'spruce 0.1.0'", meet("spruce")));
    let r = w.report(&w.app, &["--json", "doctor"]);
    r.is("spruce.path", "", "warning/checked/other_version");
    r.is("visibility.project", "", "ok/checked/private");
}

#[test]
fn ctrl_c_takes_the_probes_along() {
    let w = World::new();
    on_a_host(&w);
    let pid = w.root.join("pid");
    w.fake("ssh", &ssh(&format!("echo $$ > '{}'; sleep 60", pid.display())));
    let mut c = w.cmd(SPRUCE, &w.app).args(["doctor"]).stdout(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !pid.exists() || read(&pid).trim().is_empty() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    Command::new("kill").args(["-INT", &c.id().to_string()]).status().unwrap();
    assert_eq!(c.wait().unwrap().code(), Some(130));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!alive(read(&pid).trim()));
}

// ---- the reminder ----

const REMINDER: &str = "from an older spruce";

fn reminders(out: &Output) -> usize {
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!String::from_utf8_lossy(&out.stdout).contains(REMINDER));
    err.lines().filter(|l| l.contains(REMINDER)).count()
}

/// Instructions a person keeps elsewhere: a link to them is left alone, so they stay old.
fn kept_elsewhere(w: &World, path: &Path, name: &str) {
    let real = w.root.join(name);
    std::fs::rename(path, &real).unwrap();
    std::os::unix::fs::symlink(real, path).unwrap();
}

#[test]
fn an_ordinary_command_renews_the_old_instructions_of_the_user() {
    let w = World::new().with_agents();
    install(&w, "claude", "--global");
    install(&w, "codex", "--global");
    install(&w, "cursor", "");
    let (one, shared, project) = (w.home.join(AGENTS[0].2), w.home.join(AGENTS[1].2), w.app.join(AGENTS[3].2));
    let now = read(&one);
    let mine = format!("{OLD}mine");
    std::fs::write(&one, OLD).unwrap();
    std::fs::write(&shared, &mine).unwrap();
    // what programs read changes nothing
    w.spruce(&w.app, &["--json", "log"]);
    assert_eq!(read(&one), OLD);
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0);
    assert_eq!((read(&one), read(&shared)), (now.clone(), mine), "one that was changed by hand stays");
    let beside = std::fs::read_dir(one.parent().unwrap()).unwrap().count();
    assert_eq!(beside, 1, "no copy and no temporary file");
    // those of a project are its files: only said
    std::fs::write(&project, OLD).unwrap();
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 1);
    assert_eq!(read(&project), OLD);
    // and what git tracks is the person's to commit, also at home
    w.git(&w.home, &["init", "-q"]);
    std::fs::write(&one, OLD).unwrap();
    w.git(&w.home, &["add", "-f", AGENTS[0].2]);
    w.spruce(&w.app, &["log"]);
    assert_eq!(read(&one), OLD);
}

#[test]
fn an_ordinary_command_renews_the_old_instructions_of_antigravity_too() {
    let w = World::new().with_agents();
    install(&w, "antigravity", "--global");
    install(&w, "antigravity", "");
    let name = ".gemini/config/skills/spruce/SKILL.md";
    let (path, project) = (w.home.join(name), w.app.join(".agents/skills/spruce/SKILL.md"));
    let now = read(&path);
    let log = || assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0, "`spruce doctor --fix` does not handle it");
    std::fs::write(&path, OLD).unwrap();
    w.spruce(&w.app, &["--json", "log"]);
    assert_eq!(read(&path), OLD);
    log();
    assert_eq!((read(&path), read(&project)), (now.clone(), now));
    let beside = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
    assert_eq!(beside, 1, "no copy and no temporary file");
    // one that was changed by hand, one git tracks and a link stay, and nothing is said
    let mine = format!("{OLD}mine");
    std::fs::write(&path, &mine).unwrap();
    log();
    assert_eq!(read(&path), mine);
    std::fs::write(&path, OLD).unwrap();
    w.git(&w.home, &["init", "-q"]);
    w.git(&w.home, &["add", "-f", name]);
    log();
    assert_eq!(read(&path), OLD);
    w.git(&w.home, &["rm", "-q", "--cached", name]);
    kept_elsewhere(&w, &path, "antigravity.md");
    log();
    assert!(path.is_symlink() && read(&path) == OLD);
}

#[test]
fn a_reminder_once_a_day() {
    let mut w = World::new().with_agents();
    install(&w, "claude", "--global");
    install(&w, "codex", "--global");
    let (one, shared) = (w.home.join(AGENTS[0].2), w.home.join(AGENTS[1].2));
    kept_elsewhere(&w, &one, "one.md");
    kept_elsewhere(&w, &shared, "shared.md");
    let day = 24 * 60 * 60;
    let at = |w: &mut World, t: u64| w.set("SPRUCE_TEST_DOCTOR", format!("now={t}"));
    at(&mut w, 1_800_000_000);
    // current ones, and those somebody changed: nothing to say
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0);
    std::fs::write(&one, format!("{OLD}mine")).unwrap();
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0);

    std::fs::write(&one, OLD).unwrap();
    std::fs::write(&shared, OLD).unwrap();
    // what programs read, and what is about the installation itself, says nothing and does not use the day up
    let quiet: [&[&str]; 12] = [
        &["--json", "log"],
        &["doctor"],
        &["--version"],
        &["--help"],
        &["help", "log"],
        &["completions", "bash"],
        &["agent", "hook", "claude"],
        &["merge-driver", "lock", "a", "b", "c", "Cargo.lock"],
        &["merge-driver", "install", "--no-attributes"],
        &["worktree", "prune", "--auto"],
        &["agent", "flush", "--session", "x"],
        &["journal", "record", "--session", "x", "--type", "note", "--no-snapshot"],
    ];
    for args in quiet {
        assert_eq!(reminders(&w.spruce(&w.app, args)), 0, "{args:?}");
    }
    // many at once, in two projects: one line of one of them
    w.ok(&w.root, &["init", "app2", "--local-main"]);
    let all: Vec<Output> = std::thread::scope(|s| {
        let w = &w;
        let run = |n: usize| w.spruce(&w.root.join(if n < 6 { "app" } else { "app2" }), &["log"]);
        let all: Vec<_> = (0..12).map(|n| s.spawn(move || run(n))).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(all.iter().all(|o| o.status.success()));
    let said: Vec<String> = all
        .iter()
        .flat_map(|o| String::from_utf8_lossy(&o.stderr).lines().map(String::from).collect::<Vec<_>>())
        .filter(|l| l.contains(REMINDER))
        .collect();
    // (two installations: two processes may have taken one each)
    assert!((1..=2).contains(&said.len()), "{said:?}");
    let said = said.join("\n");
    assert!(said.contains("Claude Code") && said.contains("Codex") && said.contains("`spruce doctor --fix`"), "{said}");

    at(&mut w, 1_800_000_000 + day - 1);
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0);
    at(&mut w, 1_800_000_000 + day);
    let out = w.spruce(&w.app, &["log"]);
    assert_eq!(reminders(&out), 1, "one line for both");
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0);
    // after the update there is nothing to say
    at(&mut w, 1_800_000_000 + 3 * day);
    for p in [&one, &shared] {
        std::fs::remove_file(p).unwrap();
        std::fs::write(p, OLD).unwrap();
    }
    assert_eq!(reminders(&w.spruce(&w.app, &["log"])), 0);
    assert!(read(&one) != OLD && read(&shared) != OLD);
}

#[test]
fn the_reminder_of_a_project_is_one_for_its_worktrees() {
    let w = World::new().with_agents();
    install(&w, "cursor", "");
    std::fs::write(w.app.join(AGENTS[3].2), OLD).unwrap();
    w.git(&w.app, &["add", "-f", ".agents", ".cursor"]);
    w.git(&w.app, &["commit", "-qm", "old"]);
    let tree = w.root.join("tree");
    w.git(&w.app, &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()]);
    std::fs::create_dir_all(w.app.join("deep")).unwrap();
    let out = w.spruce(&w.app.join("deep"), &["log"]);
    assert_eq!(reminders(&out), 1);
    // every agent here that reads the shared folder
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(err.contains("Cursor") && err.contains("Codex") && !err.contains("Claude"), "{err}");
    assert_eq!(reminders(&w.spruce(&tree, &["log"])), 0);
}

#[test]
fn a_reminder_that_cannot_be_noted_changes_nothing() {
    let mut w = World::new().with_agents();
    install(&w, "claude", "--global");
    let good = w.spruce(&w.app, &["log"]);
    kept_elsewhere(&w, &w.home.join(AGENTS[0].2), "one.md");
    std::fs::write(w.home.join(AGENTS[0].2), OLD).unwrap();
    // the folder for it is a file
    std::fs::write(w.root.join("file"), "").unwrap();
    w.set("SPRUCE_CACHE_DIR", w.root.join("file/cache").to_str().unwrap());
    let out = w.spruce(&w.app, &["log"]);
    assert_eq!((out.status.code(), &out.stdout, &out.stderr), (good.status.code(), &good.stdout, &good.stderr));
    // and a command that fails fails as it did
    let out = w.spruce(&w.app, &["branch", "show", "no-such"]);
    assert_eq!(out.status.code(), Some(2));
}

// ---- secrets ----

/// The `you check` of the Ticket: a repository and a home full of secrets, seen as text, as JSON and through `--fix`.
#[test]
fn nothing_secret_is_ever_told() {
    let mut w = World::new().with_agents();
    let s = SECRET;
    for (a, config, skill, event) in AGENTS {
        for flag in ["", "--global"] {
            install(&w, a, flag);
            let base = if flag.is_empty() { &w.app } else { &w.home };
            let mut v: Value = serde_json::from_str(&read(&base.join(config))).unwrap();
            v["hooks"].as_object_mut().unwrap().remove(event);
            v["env"] = json!({ "API_KEY": s });
            std::fs::write(base.join(config), v.to_string()).unwrap();
            std::fs::write(base.join(skill), if flag.is_empty() { format!("{OLD}{s}") } else { OLD.into() }).unwrap();
        }
    }
    put(&w.home.join(".codex/auth.json"), s);
    put(&w.home.join(".claude/.credentials.json"), s);
    put(&w.app.join(".env"), &format!("TOKEN={s}\n"));
    w.git(&w.app, &["add", "-f", ".env"]);
    let t = w.root.join("t.jsonl");
    std::fs::write(&t, line("user", "u1", s)).unwrap();
    hook(&w, json!({ "session_id": "s1", "cwd": w.app, "transcript_path": t, "hook_event_name": "SessionStart" }));
    std::fs::write(&t, read(&t) + &line("assistant", "a1", s)).unwrap();
    w.git(&w.app, &["remote", "set-url", "origin", &format!("https://user:{s}@github.com/o/r.git?token={s}")]);
    let config = w.root.join("gitconfig");
    let more = format!(
        "[commit]\n\tgpgsign = true\n[user]\n\tsigningkey = {s}\n[http]\n\textraHeader = \"Authorization: {s}\"\n"
    );
    std::fs::write(&config, read(&config) + &more).unwrap();
    std::fs::create_dir_all(w.home.join(".gnupg")).unwrap();
    // every tool says it, on both sides
    let loud = format!("echo '{s}'; echo '{s}' >&2; exit 1");
    for tool in ["gpg", "gpg-connect-agent", "gh", "ssh", "ssh-add", "ssh-keygen"] {
        w.fake(tool, &loud);
    }
    let git = std::fs::canonicalize(w.bin.join("git")).unwrap();
    let real = format!("'{}' \"$@\"", git.display());
    let failing =
        format!("echo \"fatal: Authentication failed for 'https://user:{s}@github.com/o/r.git'\" >&2; exit 128");
    w.fake("git", &format!("case \" $* \" in *' ls-remote '*) {failing};; esac\nexec {real}"));
    w.set("GH_TOKEN", s);
    w.set("GITHUB_TOKEN", s);
    // (each run is searched for it, on stdout and on stderr)
    let r = w.doctor();
    r.is("remote.project", "", "blocker/checked/not_authorized");
    assert!(r.json.to_string().contains("https://github.com/o/r.git"), "the address without what opens it");
    let out = w.spruce(&w.app, &["doctor", "--fix"]);
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(said.contains("repaired") && !said.contains(s), "{said}");
    w.fix();
    // what doctor asks itself
    for part in ["place", "contents", "journal", "daemons", "publications"] {
        let out = w.spruce(&w.app, &["doctor", "--part", part]);
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert!(said.starts_with('{') && !said.contains(s), "{part}: {said}");
    }
    w.set("SPRUCE_SAFE", "1");
    w.doctor();
    w.no_agent_was_started();
}

#[test]
fn errors_of_the_command_line_keep_their_code() {
    let w = World::new();
    let out = w.spruce(&w.app, &["doctor", "--nothing"]);
    assert_eq!(out.status.code(), Some(2));
    let r = w.report(&w.app, &["--json", "--safe", "doctor"]);
    assert_eq!(r.code, 0);
}
